//! Simplify printable contours. Fill boundaries come from the offsets
//! before this stage. Studio Classic also applies a separate polygon
//! tolerance before offsetting and extracting medial axes.
use crate::geometry::{cross, twice_area as area};
use crate::{Point, Ring, Wall, WallPaths, stages::path_bytes};
use pipeline::{Artifact, Result, Stage};

/// Maximum normal deviation of an original wall vertex in micrometres.
/// Zero bypasses this stage. No new coordinates are introduced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WallResolution {
    pub max_deviation_um: u32,
}

/// Use the same winding, containment and intersection guards on closed
/// fill contours before opening them at their seam or scanline crossings.
pub(crate) fn simplify_contours(
    rings: Vec<Ring>,
    width_um: i64,
    max_deviation_um: u32,
) -> Result<Vec<Ring>> {
    let lines = WallPaths {
        loops: rings
            .into_iter()
            .map(|points| Wall {
                depth: 0,
                width_um,
                points,
            })
            .collect(),
    };
    let reduced = WallResolution { max_deviation_um }.run(&lines)?;
    Ok(reduced.loops.into_iter().map(|w| w.points).collect())
}

fn dot(a: Point, b: Point, p: Point) -> i128 {
    i128::from(b[0] - a[0]) * i128::from(p[0] - a[0]) + i128::from(b[1] - a[1]) * i128::from(p[1] - a[1])
}

// Iterative Douglas-Peucker between the four extrema. Keep the canonical
// start and both seam candidates. A fold that doubles back along the chord
// must be split even when every vertex lies inside the tolerance band.
fn simplify(
    ring: &[Point],
    tolerance: u32,
    canonical: Option<&Wall>,
    mut anchors: Vec<usize>,
) -> Vec<usize> {
    let n = ring.len();
    let original = || (0..n).collect::<Vec<_>>();
    if n <= 3 || tolerance == 0 {
        return original();
    }
    anchors.extend([0, n]);
    for axis in 0..2 {
        for sign in [-1, 1] {
            anchors.push(
                (0..n)
                    .min_by_key(|&i| (sign * ring[i][axis], ring[i][1 - axis]))
                    .unwrap(),
            );
        }
    }
    let mut arcs = Vec::new();
    if let Some(wall) = canonical {
        let seams = &wall.points;
        // Keep all canonical vertices, so every refined edge lies within a
        // single monotone, tolerance-bounded span of the seam contour.
        let mut next = 0;
        for (i, p) in ring.iter().enumerate() {
            if seams.get(next) == Some(p) {
                anchors.push(i);
                next += 1;
            }
        }
        if next != seams.len() || next == n {
            return original();
        }
        if wall.width_um <= 2 * i64::from(tolerance) {
            // The canonical contour may itself have fallen back to the
            // original ring after a winding or containment check.
            anchors.sort_unstable();
            anchors.dedup();
            anchors.pop();
            return anchors;
        }
        let mut closed = ring.to_vec();
        closed.push(ring[0]);
        arcs = crate::classic::arc_anchors(&closed, f64::from(tolerance), &mut anchors);
    }
    anchors.sort_unstable();
    anchors.dedup();
    let mut pending = anchors.windows(2).rev().map(|w| (w[0], w[1])).collect::<Vec<_>>();
    let mut arcs = arcs.as_slice();
    let mut kept = Vec::new();
    while let Some((lo, hi)) = pending.pop() {
        if hi - lo > 1 {
            let a = ring[lo];
            let b = ring[hi % n];
            let len2 = dot(a, b, b);
            let mut max_error = 0;
            let mut farthest = lo;
            let mut prior = 0;
            let mut folded = false;
            for (i, &p) in ring.iter().enumerate().take(hi).skip(lo + 1) {
                let along = dot(a, b, p);
                folded |= along <= prior || along >= len2;
                prior = along;
                let error = cross(a, b, p).abs();
                if error > max_error {
                    farthest = i;
                    max_error = error;
                }
            }
            // Avoid squaring a cross product in integer space for big meshes.
            let limit = f64::from(tolerance) * (len2 as f64).sqrt();
            // The stack visits intervals in order. Arc endpoints are fixed,
            // so each candidate lies wholly inside or outside one fitted arc.
            // Studio emits that arc. Our linear moves must also stay within
            // the resolution between the original sample points.
            while arcs.first().is_some_and(|arc| arc.end <= lo) {
                arcs = &arcs[1..];
            }
            let split_arc = arcs.first().is_some_and(|arc| {
                arc.start <= lo && !arc.allows_chord(a, b, f64::from(tolerance))
            });
            if folded || split_arc || max_error as f64 > limit {
                let i = if folded || split_arc {
                    (lo + hi) / 2
                } else {
                    farthest
                };
                pending.extend([(i, hi), (lo, i)]);
                continue;
            }
        }
        kept.push(lo);
    }
    if kept.len() < 3 { original() } else { kept }
}

#[derive(Clone, Copy)]
struct Edge {
    a: Point,
    b: Point,
    wall: usize,
    index: usize,
    shortened: bool,
}
impl Edge {
    fn low(&self, axis: usize) -> i64 {
        self.a[axis].min(self.b[axis])
    }
    fn high(&self, axis: usize) -> i64 {
        self.a[axis].max(self.b[axis])
    }
    fn straddles(&self, other: &Self) -> bool {
        let c = cross(self.a, self.b, other.a);
        let d = cross(self.a, self.b, other.b);
        c == 0 || d == 0 || c.signum() != d.signum()
    }
}

// A shortened edge must never introduce a crossing or a touch. Sweep by
// minimum X instead of checking all pairs on densely tessellated models.
fn crosses(edges: &mut [Edge], walls: &[Wall]) -> bool {
    edges.sort_unstable_by_key(|e| e.low(0));
    for (i, e) in edges.iter().enumerate() {
        for f in &edges[i + 1..] {
            if f.low(0) > e.high(0) {
                break;
            }
            if (!e.shortened && !f.shortened) || e.high(1) < f.low(1) || f.high(1) < e.low(1) {
                continue;
            }
            if e.wall == f.wall {
                let n = walls[e.wall].points.len();
                let (p, q) = if (e.index + 1) % n == f.index {
                    (e, f)
                } else {
                    (f, e)
                };
                if (p.index + 1) % n == q.index {
                    // Adjacent edges share an endpoint. Only overlap matters.
                    if cross(p.a, p.b, q.b) == 0 && dot(p.b, p.a, q.b) > 0 {
                        return true;
                    }
                    continue;
                }
            }
            if e.straddles(f) && f.straddles(e) {
                return true;
            }
        }
    }
    false
}

fn contains(ring: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if (a[1] > p[1]) != (b[1] > p[1]) && (cross(a, b, p) > 0) == (b[1] > a[1]) {
            inside = !inside
        }
    }
    inside
}

impl Stage for WallResolution {
    type Input = WallPaths;
    type Output = WallPaths;
    const NAME: &'static str = "Simplify walls";
    fn settings(&self) -> String {
        format!(
            "Wall resolution · {:.3} mm · preserve seams and winding",
            self.max_deviation_um as f64 / 1000.
        )
    }
    fn run(&self, input: &WallPaths) -> Result<WallPaths> {
        self.apply(input, None, |_| Vec::new())
    }
    fn bytes(out: &WallPaths) -> usize {
        path_bytes(out)
    }
}

/// Object-local Classic contours before overhang splitting. Both are
/// ordered subsets of the original vertices with identical loop IDs.
#[derive(Hash)]
pub struct WallContours {
    pub paths: Artifact<WallPaths>,
    pub seams: Artifact<WallPaths>,
}

#[derive(Hash)]
pub(crate) struct ClassicResolution(pub WallResolution);

impl Stage for ClassicResolution {
    type Input = WallPaths;
    type Output = WallContours;
    const NAME: &'static str = "Simplify Classic walls";
    const VERSION: u32 = 3;

    fn settings(&self) -> String {
        self.0.settings() + " · retain arc endpoints and limit chord deviation"
    }

    fn run(&self, input: &WallPaths) -> Result<WallContours> {
        let seams = self.0.run(input)?;
        let paths = self.0.apply(input, Some(&seams), |_| Vec::new())?;
        Ok(WallContours {
            paths: Artifact::new(paths),
            seams: Artifact::new(seams),
        })
    }

    fn bytes(out: &WallContours) -> usize {
        size_of::<WallContours>() + path_bytes(&out.paths) + path_bytes(&out.seams)
    }
}

impl WallResolution {
    pub(crate) fn apply(
        &self,
        input: &WallPaths,
        canonical: Option<&WallPaths>,
        anchors: impl Fn(&Wall) -> Vec<usize>,
    ) -> Result<WallPaths> {
        if input.loops.iter().any(|w| w.points.len() < 3) {
            return Err("Wall has fewer than three vertices".into());
        }
        let mut loops = Vec::with_capacity(input.loops.len());
        let mut edges = Vec::new();
        for (wall, w) in input.loops.iter().enumerate() {
            let seams = canonical.map(|c| &c.loops[wall]);
            let kept = simplify(&w.points, self.max_deviation_um, seams, anchors(w));
            let points: Ring = kept.iter().map(|&i| w.points[i]).collect();
            if kept.len() != w.points.len() {
                if area(&points).signum() != area(&w.points).signum() {
                    return Ok(input.clone());
                }
                // A tiny hole could fall entirely inside the removed strip
                // without ever intersecting a new edge. Its anchor survives.
                for (other, hole) in input.loops.iter().enumerate() {
                    if wall != other
                        && contains(&points, hole.points[0]) != contains(&w.points, hole.points[0])
                    {
                        return Ok(input.clone());
                    }
                }
            }
            for (index, &start) in kept.iter().enumerate() {
                let end = kept.get(index + 1).copied().unwrap_or(w.points.len());
                edges.push(Edge {
                    a: w.points[start],
                    b: w.points[end % w.points.len()],
                    wall,
                    index,
                    shortened: end > start + 1,
                });
            }
            loops.push(Wall { points, ..*w });
        }
        if crosses(&mut edges, &loops) {
            return Ok(input.clone());
        }
        Ok(WallPaths { loops })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(paths: Vec<Ring>, limit: u32) -> WallPaths {
        let paths = WallPaths {
            loops: paths
                .into_iter()
                .map(|points| Wall {
                    points,
                    width_um: 420,
                    depth: 0,
                })
                .collect(),
        };
        WallResolution {
            max_deviation_um: limit,
        }
        .run(&paths)
        .unwrap()
    }
    fn circle(r: f64) -> Ring {
        (0..720)
            .map(|i| {
                let (s, c) = (std::f64::consts::TAU * i as f64 / 720.).sin_cos();
                [(c * r).round() as i64, (s * r).round() as i64]
            })
            .collect()
    }
    #[test]
    fn circles_preserve_winding_seams_and_the_full_vertex_error_bound() {
        let outer = circle(20000.);
        let mut inner = circle(10000.);
        inner.reverse();
        let original = vec![outer, inner];
        let result = run(original.clone(), 12);
        for (src, w) in original.iter().zip(result.loops) {
            assert_eq!(area(src).signum(), area(&w.points).signum());
            assert!(w.points.len() < src.len() / 2);
            assert_eq!(src[0], w.points[0]);
            for sign in [-1, 1] {
                let key = |p: &&Point| (p[1] * sign, p[0]);
                assert_eq!(src.iter().min_by_key(key), w.points.iter().min_by_key(key));
            }
            let mut i = 0;
            for (&a, &b) in w.points.iter().zip(w.points.iter().cycle().skip(1)) {
                assert_eq!(src[i], a);
                i += 1;
                while i < src.len() && src[i] != b {
                    let p = src[i];
                    assert!((0..=dot(a, b, b)).contains(&dot(a, b, p)));
                    assert!(cross(a, b, p).pow(2) <= 12 * 12 * dot(a, b, b));
                    i += 1;
                }
            }
            assert_eq!(i, src.len());
        }
    }

    #[test]
    fn classic_retains_the_arc_tangent_but_keeps_canonical_seam_candidates() {
        // A straight run tangent to a 500 µm quarter circle. The first
        // sampled arc chord is shallow enough to hide the tangent in DP.
        let points = vec![
            [0, 0],
            [2000, 0],
            [2098, 10],
            [2191, 38],
            [2278, 84],
            [2354, 146],
            [2416, 222],
            [2462, 309],
            [2490, 402],
            [2500, 500],
            [2500, 2000],
            [0, 2000],
        ];
        let source = WallPaths {
            loops: vec![Wall {
                points: points.clone(),
                depth: 0,
                width_um: 420,
            }],
        };
        let resolution = WallResolution {
            max_deviation_um: 12,
        };
        let fitted = ClassicResolution(resolution).run(&source).unwrap();
        let seams = &fitted.seams.loops[0].points;
        let paths = &fitted.paths.loops[0].points;
        assert_eq!(*seams, resolution.run(&source).unwrap().loops[0].points);
        assert!(!seams.contains(&[2000, 0]));
        assert!(paths.contains(&[2000, 0]));
        assert!(paths.len() < points.len());
        let subsequence = |a: &[Point], b: &[Point]| {
            let mut source = b.iter();
            a.iter().all(|p| source.any(|q| p == q))
        };
        assert!(subsequence(seams, paths));
        assert!(subsequence(paths, &points));
        let unchanged = ClassicResolution(WallResolution::default())
            .run(&source)
            .unwrap();
        assert_eq!(unchanged.paths.loops[0].points, points);
        assert_eq!(unchanged.seams.loops[0].points, points);
    }

    #[test]
    fn classic_checks_the_chord_between_unevenly_sampled_wall_vertices() {
        // The middle vertex is 11 µm from the shortcut. Its fitted arc
        // reaches 13.1 µm at X = 0, between the original sample points.
        let points = vec![
            [-500, 0],
            [-200, 11],
            [500, 0],
            [500, -1000],
            [1000, -1000],
            [1000, 1000],
            [-500, 1000],
        ];
        let source = WallPaths {
            loops: vec![Wall {
                points,
                depth: 0,
                width_um: 420,
            }],
        };
        let resolve = |max_deviation_um| {
            ClassicResolution(WallResolution { max_deviation_um })
                .run(&source)
                .unwrap()
        };
        let fitted = resolve(12);
        assert!(!fitted.seams.loops[0].points.contains(&[-200, 11]));
        assert!(fitted.paths.loops[0].points.contains(&[-200, 11]));
        assert!(!resolve(14).paths.loops[0].points.contains(&[-200, 11]));
    }

    #[test]
    fn zero_tolerance_and_small_features_keep_their_vertices() {
        let dense = circle(1000.);
        assert_eq!(run(vec![dense.clone()], 0).loops[0].points, dense);
        let tiny = vec![[5, 5], [6, 5], [6, 6]];
        assert_eq!(run(vec![tiny.clone()], 100).loops[0].points, tiny);
        let corner = vec![[0, 0], [200, 0], [210, 25], [250, 25], [250, 250], [0, 250]];
        assert_eq!(run(vec![corner.clone()], 12).loops[0].points, corner);
    }

    #[test]
    fn reject_a_shortcut_that_swallows_or_intersects_a_nearby_loop() {
        let notch = vec![
            [0, 0],
            [1000, 0],
            [1000, 1000],
            [600, 1000],
            [500, 990],
            [400, 1000],
            [0, 1000],
        ];
        assert_eq!(run(vec![notch.clone()], 12).loops[0].points.len(), 4);
        for top in [999, 1003] {
            let neighbor = vec![[500, 994], [505, top], [495, top]];
            let out = run(vec![notch.clone(), neighbor.clone()], 12);
            assert_eq!(out.loops[0].points, notch);
            assert_eq!(out.loops[1].points, neighbor);
        }
    }
}
