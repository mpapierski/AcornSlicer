//! Simplify printable contours. Fill boundaries come from the offsets
//! before this stage. Studio Classic also applies a separate polygon
//! tolerance before offsetting and extracting medial axes.
use crate::classic::WallArc;
use crate::geometry::{cross, twice_area as area};
use crate::{Point, Ring, Wall, WallPaths, stages::path_bytes};
use pipeline::{Artifact, Result, Stage};

/// Minimum length in µm for newly introduced wall subdivisions.
/// Original facets can be shorter.
pub(crate) const MIN_SPLIT: f64 = 100.;

/// Maximum normal deviation of an original wall vertex in micrometres.
/// Zero bypasses this stage. Only Classic arc projection can add points.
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
    canonical: Option<(&Wall, &[WallArc])>,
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
    let mut arcs: &[WallArc] = &[];
    if let Some((wall, fitted)) = canonical {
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
        arcs = fitted;
        anchors.extend(arcs.iter().flat_map(|fit| [fit.start, fit.end]));
    }
    anchors.sort_unstable();
    anchors.dedup();
    let mut pending = anchors
        .windows(2)
        .rev()
        .map(|w| (w[0], w[1]))
        .collect::<Vec<_>>();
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
fn crosses(edges: &mut [Edge], points: impl Fn(usize) -> usize) -> bool {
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
                let n = points(e.wall);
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

/// Reuse the contour intersection check on open sparse chains. The
/// absent closing edge leaves the first and last segments non-adjacent.
/// Existing touches between two unchanged paths are unaffected.
pub(crate) fn crosses_after_fit(original: &[Ring], paths: &[Ring]) -> bool {
    if original == paths {
        return false;
    }
    let mut edges = Vec::new();
    for (wall, path) in paths.iter().enumerate() {
        let shortened = *path != original[wall];
        edges.extend(
            path.array_windows()
                .enumerate()
                .map(|(index, &[a, b])| Edge {
                    wall,
                    index,
                    a,
                    b,
                    shortened,
                }),
        );
    }
    crosses(&mut edges, |i| paths[i].len())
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

/// Check a complete set of closed contours after simplification. A
/// narrow-band pass can remove the initial vertex or move a corner, so
/// unlike a wall simplification there is no fixed first vertex per ring.
pub(crate) fn preserves_contours(original: &[Ring], reduced: &[Ring]) -> bool {
    preserves_loops(original, reduced, |ring| ring)
}

fn preserves_loops<T>(original: &[T], reduced: &[T], points: impl Fn(&T) -> &[Point]) -> bool {
    if original.len() != reduced.len() {
        return false;
    }
    let mut edges = Vec::new();
    for (wall, (source, ring)) in original.iter().zip(reduced).enumerate() {
        let (source, ring) = (points(source), points(ring));
        if ring.len() < 3 || area(ring).signum() != area(source).signum() {
            return false;
        }
        if ring != source {
            for (other, hole) in original.iter().enumerate() {
                let hole = points(hole);
                if wall != other && contains(ring, hole[0]) != contains(source, hole[0]) {
                    return false;
                }
            }
        }
        let shortened = ring != source;
        for (index, [a, b]) in crate::geometry::edges(ring).enumerate() {
            edges.push(Edge {
                a,
                b,
                wall,
                index,
                shortened,
            });
        }
    }
    !crosses(&mut edges, |i| points(&reduced[i]).len())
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
        self.apply(input, None, |_, _| Vec::new())
    }
    fn bytes(out: &WallPaths) -> usize {
        path_bytes(out)
    }
}

/// A replacement of a consecutive run of raw edges by printable chords.
/// Ranges index edges, so an exclusive end equal to the ring length
/// identifies the closing point. The sweep is positive counterclockwise.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct WallCurve {
    pub wall: usize,
    pub source: std::ops::Range<usize>,
    pub output: std::ops::Range<usize>,
    pub center_nm: [i64; 2],
    pub sweep_urad: i64,
}

/// All projections use the same object-local loop IDs. Seams and retained
/// vertices are ordered subsets of the offsets. Only the printable path
/// can contain additional coordinates, each covered by a curve record.
#[derive(Hash)]
pub struct WallContours {
    /// Number of loops offered to the fitter on the 10 nm section grid.
    pub section_loops: usize,
    pub paths: Artifact<WallPaths>,
    pub retained: Artifact<WallPaths>,
    pub seams: Artifact<WallPaths>,
    pub curves: Artifact<Vec<WallCurve>>,
    /// External fitted spans before any printable chord substitutions.
    pub(crate) arc_ends: Artifact<Vec<Vec<usize>>>,
}

#[derive(Hash)]
pub(crate) struct WallSamples {
    pub paths: Artifact<WallPaths>,
    pub detail: Artifact<crate::classic::WallDetail>,
    pub origin: Point,
}

#[derive(Hash)]
pub(crate) struct ClassicResolution(pub WallResolution);

impl Stage for ClassicResolution {
    type Input = (
        Artifact<WallSamples>,
        Artifact<crate::overhang::WallTransitions>,
    );
    type Output = WallContours;
    const NAME: &'static str = "Simplify Classic walls";
    const VERSION: u32 = 8;

    fn settings(&self) -> String {
        self.0.settings() + " · fit Classic arcs on section samples and verify printable chords"
    }

    fn run(&self, (input, cuts): &Self::Input) -> Result<WallContours> {
        self.fit_samples(&input.paths, &input.detail, input.origin, cuts)
    }

    fn bytes(out: &WallContours) -> usize {
        let extra = if out.curves.is_empty() {
            0
        } else {
            path_bytes(&out.paths) + out.curves.capacity() * size_of::<WallCurve>()
        };
        let ends = out.arc_ends.capacity() * size_of::<Vec<usize>>()
            + out
                .arc_ends
                .iter()
                .map(|v| v.capacity() * size_of::<usize>())
                .sum::<usize>();
        size_of::<WallContours>()
            + path_bytes(&out.retained)
            + path_bytes(&out.seams)
            + extra
            + ends
    }
}

impl ClassicResolution {
    #[cfg(test)]
    fn fit(
        &self,
        input: &WallPaths,
        cuts: &crate::overhang::WallTransitions,
    ) -> Result<WallContours> {
        self.fit_samples(input, &Default::default(), [0; 2], cuts)
    }

    fn fit_samples(
        &self,
        input: &WallPaths,
        detail: &crate::classic::WallDetail,
        origin: Point,
        cuts: &crate::overhang::WallTransitions,
    ) -> Result<WallContours> {
        let mut section_loops = 0;
        let seams = self.0.run(input)?;
        let tolerance = self.0.max_deviation_um;
        let fits = input
            .loops
            .iter()
            .enumerate()
            .map(|(i, w)| {
                if tolerance == 0 || w.width_um <= 2 * i64::from(tolerance) || w.points.len() <= 3 {
                    return Vec::new();
                }
                // The raw loop and the support cuts stay on the object
                // grid. Only unambiguous cycles have a matching native
                // sample for every index, including the closing edge.
                let restored = detail.restore(i, &w.points, origin);
                let native = restored.is_some();
                section_loops += usize::from(native);
                let mut closed = restored.unwrap_or_else(|| w.points.clone());
                closed.push(closed[0]);
                let mut start = 0;
                let mut fits = Vec::new();
                for end in cuts.for_wall(i).chain(std::iter::once(w.points.len())) {
                    let segment = &closed[start..=end];
                    let arcs = if native {
                        crate::classic::fine_wall_arcs(segment, f64::from(tolerance))
                    } else {
                        crate::classic::wall_arcs(segment, f64::from(tolerance))
                    };
                    for mut fit in arcs {
                        if native {
                            fit.translate_ticks(origin);
                        }
                        fit.start += start;
                        fit.end += start;
                        fits.push(fit);
                    }
                    start = end;
                }
                fits
            })
            .collect::<Vec<_>>();
        let retained = Artifact::new(self.0.apply(input, Some((&seams, &fits)), |i, _| {
            cuts.for_wall(i).collect()
        })?);
        let (paths, curves) = project(input, &retained, &fits, f64::from(tolerance));
        let arc_ends = input
            .loops
            .iter()
            .zip(&fits)
            .map(|(w, arcs)| {
                if w.depth == 0 {
                    arcs.iter().flat_map(|fit| [fit.start, fit.end]).collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        Ok(WallContours {
            section_loops,
            arc_ends: Artifact::new(arc_ends),
            paths,
            retained,
            seams: Artifact::new(seams),
            curves: Artifact::new(curves),
        })
    }
}

// ArcFitter retains the fit from the unsimplified contour while simplifying
// the polyline in each piece. Only substitute complete, proven intervals.
// Topology is checked again after quantization, against *all* other loops.
fn project(
    input: &WallPaths,
    retained: &Artifact<WallPaths>,
    fits: &[Vec<WallArc>],
    tolerance: f64,
) -> (Artifact<WallPaths>, Vec<WallCurve>) {
    let fallback = || (retained.clone(), Vec::new());
    let mut paths = WallPaths {
        loops: Vec::with_capacity(fits.len()),
    };
    let mut curves = Vec::new();
    let mut edges = Vec::new();
    for (wall, (w, arcs)) in retained.loops.iter().zip(fits).enumerate() {
        let start = curves.len();
        let mut points = Vec::with_capacity(w.points.len());
        let mut next = 0;
        if !arcs.is_empty() {
            let mut closed = input.loops[wall].points.clone();
            closed.push(closed[0]);
            for fit in arcs {
                let Some(chords) = fit.wall_chords(&closed, tolerance) else {
                    continue;
                };
                // The endpoints were protected during simplification.
                while next < w.points.len() && w.points[next] != chords[0] {
                    points.push(w.points[next]);
                    next += 1;
                }
                if next == w.points.len() {
                    return fallback();
                }
                let from = next;
                next += 1;
                while next < w.points.len() && w.points[next] != closed[fit.end] {
                    next += 1;
                }
                if w.points[next % w.points.len()] != closed[fit.end] {
                    return fallback();
                }
                let body = &chords[..chords.len() - 1];
                if body != &w.points[from..next] {
                    curves.push(WallCurve {
                        wall,
                        source: fit.start..fit.end,
                        output: points.len()..points.len() + body.len(),
                        center_nm: fit.center_nm(),
                        sweep_urad: fit.sweep_urad(),
                    });
                }
                points.extend_from_slice(body);
            }
        }
        points.extend_from_slice(&w.points[next..]);
        if curves.len() != start {
            if points.len() < 3 || area(&points).signum() != area(&w.points).signum() {
                return fallback();
            }
            for (other, hole) in retained.loops.iter().enumerate() {
                if wall != other
                    && contains(&points, hole.points[0]) != contains(&w.points, hole.points[0])
                {
                    return fallback();
                }
            }
        }
        let mut changed = curves[start..].iter().peekable();
        for (index, [a, b]) in crate::geometry::edges(&points).enumerate() {
            if changed.peek().is_some_and(|c| c.output.end <= index) {
                changed.next();
            }
            edges.push(Edge {
                a,
                b,
                wall,
                index,
                shortened: changed.peek().is_some_and(|c| c.output.contains(&index)),
            });
        }
        paths.loops.push(Wall { points, ..*w });
    }
    if curves.is_empty() || crosses(&mut edges, |i| paths.loops[i].points.len()) {
        fallback()
    } else {
        (Artifact::new(paths), curves)
    }
}

fn seam_indices(closed: &[Point], tolerance: f64, mut cuts: Vec<usize>) -> Vec<usize> {
    let n = closed.len() - 1;
    cuts.extend([0, n]);
    cuts.sort_unstable();
    cuts.dedup();
    let mut kept = Vec::new();
    for &[a, b] in cuts.array_windows() {
        crate::geometry::visit_simplified(&closed[a..=b], tolerance, false, |j| {
            if a + j < b {
                kept.push(a + j);
            }
        });
    }
    if kept.len() < 3 {
        (0..n).collect()
    } else {
        kept
    }
}

/// Opening candidates and their 10 nm offsets. Only the projected
/// contours participate in choosing the final printable edge.
#[derive(Hash)]
pub struct SeamGeometry {
    pub paths: Artifact<WallPaths>,
    pub(crate) detail: Artifact<crate::classic::WallDetail>,
    /// Projected support intersections on the external contours.
    pub crossings: Ring,
}

pub(crate) struct SeamSection {
    pub points: Ring,
    pub changes: Vec<usize>,
    pub crossings: Vec<usize>,
}

impl WallResolution {
    /// Resolve openings on the source contour. Reuse the fitted arc
    /// boundaries unless a support intersection changed the samples.
    pub(crate) fn seam_contours(
        &self,
        samples: &WallSamples,
        transitions: &crate::WallTransitions,
        arc_ends: &[Vec<usize>],
        mut sections: std::collections::BTreeMap<usize, SeamSection>,
    ) -> Result<SeamGeometry> {
        let scale = crate::geometry::FinePolygons::UNITS_PER_UM;
        let tolerance = f64::from(self.max_deviation_um);
        let mut loops = Vec::with_capacity(samples.paths.loops.len());
        let mut detail = crate::classic::WallDetail::default();
        let mut crossings = Vec::new();
        for (i, wall) in samples.paths.loops.iter().enumerate() {
            if wall.points.len() < 3 {
                return Err("Wall has fewer than three vertices".into());
            }
            let project = |p: Point| p.map(|x| (x as f64 / scale as f64).round() as i64);
            let (points, native) = if wall.depth > 0 || tolerance == 0. {
                let kept = simplify(&wall.points, self.max_deviation_um, None, Vec::new());
                (kept.into_iter().map(|j| wall.points[j]).collect(), vec![])
            } else if let Some(section) = sections.remove(&i) {
                let mut ring = section.points;
                let mut cuts = section.crossings;
                crossings.extend(cuts.iter().map(|&j| project(ring[j])));
                cuts.extend(section.changes);
                // Fit in the same mesh-centred frame as ClassicResolution.
                // Absolute determinants and integer division depend on it.
                let [x, y] = samples.origin;
                for p in &mut ring {
                    p[0] -= x;
                    p[1] -= y;
                }
                ring.push(ring[0]);
                cuts.extend([0, ring.len() - 1]);
                cuts.sort_unstable();
                cuts.dedup();
                if wall.width_um > 2 * i64::from(self.max_deviation_um) {
                    let mut arcs = Vec::new();
                    for &[a, b] in cuts.array_windows() {
                        for fit in crate::classic::fine_wall_arcs(&ring[a..=b], tolerance) {
                            arcs.extend([a + fit.start, a + fit.end]);
                        }
                    }
                    cuts.extend(arcs);
                }
                let native: Ring = seam_indices(&ring, tolerance * scale as f64, cuts)
                    .into_iter()
                    .map(|j| [ring[j][0] + x, ring[j][1] + y])
                    .collect();
                let mut projected: Ring = native.iter().copied().map(project).collect();
                projected.dedup();
                if projected.first() == projected.last() {
                    projected.pop();
                }
                (projected, native)
            } else {
                let mut cuts = arc_ends[i].clone();
                cuts.extend(transitions.for_wall(i));
                let (mut ring, units) = match samples.detail.restore(i, &wall.points, [0; 2]) {
                    Some(ring) => (ring, scale),
                    None => (wall.points.clone(), 1),
                };
                ring.push(ring[0]);
                let kept = seam_indices(&ring, tolerance * units as f64, cuts);
                let points = kept.iter().map(|&j| wall.points[j]).collect();
                let native = if units == scale {
                    kept.iter().map(|&j| ring[j]).collect()
                } else {
                    vec![]
                };
                (points, native)
            };
            detail.push_retained(&points, &native);
            loops.push(Wall { points, ..*wall });
        }
        if preserves_loops(&samples.paths.loops, &loops, |w| &w.points) {
            Ok(SeamGeometry {
                paths: Artifact::new(WallPaths { loops }),
                detail: Artifact::new(detail),
                crossings,
            })
        } else {
            Ok(SeamGeometry {
                paths: samples.paths.clone(),
                detail: samples.detail.clone(),
                crossings: vec![],
            })
        }
    }

    pub(crate) fn apply(
        &self,
        input: &WallPaths,
        canonical: Option<(&WallPaths, &[Vec<WallArc>])>,
        anchors: impl Fn(usize, &Wall) -> Vec<usize>,
    ) -> Result<WallPaths> {
        self.select(input, |wall, w| {
            let seams = canonical.map(|(c, fits)| (&c.loops[wall], fits[wall].as_slice()));
            simplify(&w.points, self.max_deviation_um, seams, anchors(wall, w))
        })
    }

    fn select(
        &self,
        input: &WallPaths,
        indices: impl Fn(usize, &Wall) -> Vec<usize>,
    ) -> Result<WallPaths> {
        if input.loops.iter().any(|w| w.points.len() < 3) {
            return Err("Wall has fewer than three vertices".into());
        }
        let mut loops = Vec::with_capacity(input.loops.len());
        let mut edges = Vec::new();
        for (wall, w) in input.loops.iter().enumerate() {
            let kept = indices(wall, w);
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
        if crosses(&mut edges, |i| loops[i].points.len()) {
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
    fn seam_angle_arms_keep_the_tangents_of_a_concave_notch() {
        // A 1 mm quarter circle between tangent lines. The support
        // change at #12 is on the adjoining straight piece.
        let mut points = vec![[0, 1000]];
        for i in 0..=10 {
            let (s, c) = (i as f64 * std::f64::consts::FRAC_PI_2 / 10.).sin_cos();
            points.push([
                (1000. * c).round() as i64 - 1000,
                (-1000. * s).round() as i64,
            ]);
        }
        points.extend([
            [-2000, -1000],
            [-3000, -1000],
            [-3000, -2000],
            [1000, -2000],
            [1000, 2000],
            [-1000, 2000],
        ]);
        let samples = WallSamples {
            paths: Artifact::new(WallPaths {
                loops: vec![Wall {
                    depth: 0,
                    width_um: 420,
                    points: points.clone(),
                }],
            }),
            detail: Artifact::default(),
            origin: [0; 2],
        };
        let cuts = crate::WallTransitions {
            vertices: vec![(0, 12)],
        };
        let resolution = WallResolution {
            max_deviation_um: 12,
        };
        let fitted = ClassicResolution(resolution)
            .fit(&samples.paths, &cuts)
            .unwrap();
        assert_eq!(&fitted.arc_ends[0][..2], &[1, 11]);
        let contours = resolution
            .seam_contours(&samples, &cuts, &fitted.arc_ends, Default::default())
            .unwrap();
        assert_eq!(&contours.paths.loops[0].points[..13], &points[..13]);
        assert!(!fitted.seams.loops[0].points.contains(&points[1]));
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
        let fitted = ClassicResolution(resolution)
            .fit(&source, &Default::default())
            .unwrap();
        let seams = &fitted.seams.loops[0].points;
        let paths = &fitted.retained.loops[0].points;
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
            .fit(&source, &Default::default())
            .unwrap();
        assert_eq!(unchanged.paths.loops[0].points, points);
        assert_eq!(unchanged.seams.loops[0].points, points);
    }

    #[test]
    fn printable_chords_keep_ordered_endpoints_and_support_changes_in_both_windings() {
        let fit = ClassicResolution(WallResolution {
            max_deviation_um: 12,
        });
        let cuts = crate::WallTransitions {
            vertices: vec![(0, 0), (0, 6), (0, 12), (0, 18)],
        };
        for sign in [-1, 1] {
            let raw: Ring = (0..24)
                .map(|i| {
                    let a = std::f64::consts::TAU * f64::from(i * sign) / 24.;
                    [
                        (1000. * a.cos()).round() as i64,
                        (1000. * a.sin()).round() as i64,
                    ]
                })
                .collect();
            let input = WallPaths {
                loops: vec![Wall {
                    depth: 0,
                    width_um: 420,
                    points: raw.clone(),
                }],
            };
            let result = fit.fit(&input, &cuts).unwrap();
            let sampled = &result.paths.loops[0].points;
            assert!(sampled.len() > raw.len());
            assert_eq!(area(sampled).signum(), area(&raw).signum());
            for (_, i) in &cuts.vertices {
                assert!(sampled.contains(&raw[*i]));
                assert!(
                    result
                        .curves
                        .iter()
                        .all(|c| *i <= c.source.start || *i >= c.source.end)
                );
            }
            assert!(result.curves.iter().any(|c| c.source.end == raw.len()));
            for c in result.curves.iter() {
                assert!(c.output.clone().all(|i| {
                    let a = sampled[i];
                    let b = sampled[(i + 1) % sampled.len()];
                    ((b[0] - a[0]) as f64).hypot((b[1] - a[1]) as f64) >= MIN_SPLIT
                }));
                assert_eq!(c.sweep_urad.signum(), i64::from(sign));
                assert_eq!(raw[c.source.start], sampled[c.output.start]);
                assert_eq!(
                    raw[c.source.end % raw.len()],
                    sampled[c.output.end % sampled.len()]
                );
            }
            let repeated = fit.fit(&input, &cuts).unwrap();
            assert_eq!(result.curves.fingerprint(), repeated.curves.fingerprint());
            assert_eq!(result.paths.fingerprint(), repeated.paths.fingerprint());
        }
    }

    #[test]
    fn fitted_wall_cannot_move_across_a_neighbor() {
        let fit = ClassicResolution(WallResolution {
            max_deviation_um: 12,
        });
        let wall = |points| Wall {
            depth: 0,
            width_um: 420,
            points,
        };
        let mut input = WallPaths {
            loops: vec![wall(vec![
                [-500, 0],
                [0, 10],
                [500, 0],
                [500, 1000],
                [-500, 1000],
            ])],
        };
        let plain = fit.fit(&input, &Default::default()).unwrap();
        assert!(!plain.curves.is_empty());
        // The circular chord rises above y = 6 at x = 250, whereas
        // the original straight segment passes through y = 5.
        input
            .loops
            .push(wall(vec![[250, 6], [250, 12], [254, 12], [254, 6]]));
        let guarded = fit.fit(&input, &Default::default()).unwrap();
        assert!(guarded.curves.is_empty());
        assert_eq!(guarded.paths.fingerprint(), guarded.retained.fingerprint());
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
                .fit(&source, &Default::default())
                .unwrap()
        };
        let fitted = resolve(12);
        assert!(!fitted.seams.loops[0].points.contains(&[-200, 11]));
        assert!(fitted.retained.loops[0].points.contains(&[-200, 11]));
        assert!(!resolve(14).retained.loops[0].points.contains(&[-200, 11]));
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
