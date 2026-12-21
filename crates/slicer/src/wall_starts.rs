// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, GCode/SeamPlacer.cpp:1608-1664
//! (split at a vertex or projected point) and GCode.cpp:6082-6110 (clip
//! the tail after choosing the start). Keep the source loop unmodified.
//! A traversal references its source edges even after micron rounding.
use crate::{Point, Seam, Segment, Wall, WallBand, WallPaths, geometry};
use pipeline::{Artifact, Result, Stage};

/// Studio's print_in_clockwise controls the final extrusion direction.
/// Original contour winding stays available to offsets and nesting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LoopDirection {
    #[default]
    Source,
    CounterClockwise,
    Clockwise,
}

/// Indexed exactly like the final, possibly subdivided, WallPaths.
#[derive(Hash)]
pub struct WallStarts {
    pub loops: Artifact<Vec<WallStart>>,
    /// Sorted by the exact directed segment that will be deposited.
    pub limits: Artifact<Vec<(Segment, WallBand)>>,
    /// A vertex rotation alone leaves the contact geometry unchanged.
    pub changed: bool,
}

/// A directed traversal, starting partway along `edge` or at its first vertex.
/// An interior start may visit that source edge twice.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WallStart {
    pub edge: usize,
    pub entry: Point,
    pub exit: Point,
    pub segments: usize,
    /// Walk source edges backwards, keeping the projected seam on `edge`.
    pub reversed: bool,
}

impl WallStart {
    fn first_edge(self, ring: &[Point]) -> usize {
        if self.reversed && self.entry == ring[self.edge] {
            (self.edge + ring.len() - 1) % ring.len()
        } else {
            self.edge
        }
    }

    pub(crate) fn source_edge(self, ring: &[Point], step: usize) -> usize {
        if self.reversed {
            (self.first_edge(ring) + ring.len() - step) % ring.len()
        } else {
            (self.edge + step) % ring.len()
        }
    }

    pub(crate) fn piece(self, ring: &[Point], step: usize) -> Segment {
        let i = self.source_edge(ring, step);
        let j = (i + 1) % ring.len();
        let [a, b] = if self.reversed { [j, i] } else { [i, j] };
        [
            if step == 0 { self.entry } else { ring[a] },
            if step + 1 == self.segments {
                self.exit
            } else {
                ring[b]
            },
        ]
    }

    /// The same pieces, in the same direction, for deposition and contact checks.
    pub fn pieces(self, wall: &Wall) -> impl ExactSizeIterator<Item = Segment> + '_ {
        (0..self.segments).map(move |step| self.piece(&wall.points, step))
    }

    pub(crate) fn new(
        ring: &[Point],
        edge: usize,
        entry: Point,
        gap_um: u32,
        direction: LoopDirection,
    ) -> Self {
        // GCode::extrude_loop normalizes winding on a copy before
        // clipping. Preserve the source indices of overhangs and widths.
        let reversed = match direction {
            LoopDirection::Source => false,
            LoopDirection::CounterClockwise => geometry::twice_area(ring) < 0,
            LoopDirection::Clockwise => geometry::twice_area(ring) > 0,
        };
        let closed = Self {
            reversed,
            edge,
            entry,
            exit: entry,
            segments: ring.len() + usize::from(entry != ring[edge]),
        };
        let mut path = closed;
        let mut remaining = f64::from(gap_um);
        while remaining > 0. {
            let [a, b] = path.piece(ring, path.segments - 1);
            let d = geometry::sub(xy(b), xy(a));
            let length = d[0].hypot(d[1]);
            if remaining < length {
                let end = rounded(geometry::along(xy(a), d, (length - remaining) / length));
                if !near(end, a) {
                    path.exit = end;
                    return path;
                }
            }
            // Drop entire tail edges, including any newly created sliver.
            // An excessive gap must never erase a wall or change loop IDs.
            if path.segments == 1 {
                return closed;
            }
            path.segments -= 1;
            path.exit = a;
            remaining -= length;
        }
        path
    }
}

fn xy(p: Point) -> [f64; 2] {
    p.map(|x| x as f64)
}
fn rounded(p: [f64; 2]) -> Point {
    p.map(|x| x.round() as i64)
}

// On the integer grid, distances below Studio's 1.5 µm threshold are
// exactly the eight neighbours and the vertex itself.
fn near(a: Point, b: Point) -> bool {
    a[0].abs_diff(b[0]) <= 1 && a[1].abs_diff(b[1]) <= 1
}

pub(crate) fn project(ring: &[Point], target: Point) -> (usize, Point) {
    let point = xy(target);
    let (_, edge, [a, b]) = geometry::edges(ring)
        .enumerate()
        .map(|(i, [a, b])| (geometry::distance2(point, xy(a), xy(b)), i, [a, b]))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap();
    let [dx, dy] = geometry::sub(xy(b), xy(a));
    let [x, y] = geometry::sub(point, xy(a));
    let t = ((x * dx + y * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
    let p = rounded(geometry::along(xy(a), [dx, dy], t));
    if p == b || (near(p, b) && !near(p, a)) {
        ((edge + 1) % ring.len(), b)
    } else if near(p, a) {
        (edge, a)
    } else {
        (edge, p)
    }
}

impl WallStarts {
    /// Apply one object-local XY target per loop. Targets may come from
    /// another contour or layer. Project onto the corresponding final ring.
    /// Pass the sorted limits from the same WallBands, or an empty artifact
    /// for unclassified walls. A gap that would erase a loop leaves it closed.
    pub fn from_targets(
        walls: &WallPaths,
        limits: &Artifact<Vec<(Segment, WallBand)>>,
        targets: &[Point],
        gap_um: u32,
    ) -> Result<Self> {
        Self::projected(walls, limits, targets, gap_um, LoopDirection::Source)
    }

    fn projected(
        walls: &WallPaths,
        limits: &Artifact<Vec<(Segment, WallBand)>>,
        targets: &[Point],
        gap_um: u32,
        direction: LoopDirection,
    ) -> Result<Self> {
        if targets.len() != walls.loops.len() {
            return Err("Wall target and loop counts differ".into());
        }
        if !limits.is_sorted_by_key(|&(s, _)| s) {
            return Err("Wall limits must be sorted by directed segment".into());
        }
        Self::build(walls, limits, gap_um, direction, |i, ring| {
            project(ring, targets[i])
        })
    }

    fn build(
        walls: &WallPaths,
        limits: &Artifact<Vec<(Segment, WallBand)>>,
        gap_um: u32,
        direction: LoopDirection,
        choose: impl Fn(usize, &[Point]) -> (usize, Point),
    ) -> Result<Self> {
        let mut loops = Vec::with_capacity(walls.loops.len());
        let mut changed = false;
        for (i, wall) in walls.loops.iter().enumerate() {
            let ring = &wall.points;
            if ring.len() < 3 || geometry::edges(ring).any(|[a, b]| a == b) {
                return Err("Invalid wall loop at seam selection".into());
            }
            let (edge, entry) = choose(i, ring);
            let start = WallStart::new(ring, edge, entry, gap_um, direction);
            changed |= start.reversed
                || entry != ring[edge]
                || start.exit != entry
                || start.segments != ring.len();
            loops.push(start);
        }
        let limits = if changed && !limits.is_empty() {
            // Inherit the band of the source edge. A split can add two
            // matches and a gap can remove whole classified edges. Testing
            // collinearity of rounded pieces would lose diagonal segments.
            let mut mapped = Vec::with_capacity(limits.len());
            let mut found = 0;
            for (wall, start) in walls.loops.iter().zip(&loops) {
                let ring = &wall.points;
                for (i, source) in geometry::edges(ring).enumerate() {
                    let Ok(k) = limits.binary_search_by_key(&source, |&(s, _)| s) else {
                        continue;
                    };
                    found += 1;
                    // The first edge may occur again at the end. Count a
                    // source even if the gap consumed every piece of it.
                    let first = if start.reversed {
                        (start.first_edge(ring) + ring.len() - i) % ring.len()
                    } else {
                        (i + ring.len() - start.edge) % ring.len()
                    };
                    for step in (first..start.segments).step_by(ring.len()) {
                        mapped.push((start.piece(ring, step), limits[k].1));
                    }
                }
            }
            if found != limits.len() {
                return Err("Wall limits disagree with source loops".into());
            }
            mapped.sort_unstable_by_key(|&(s, _)| s);
            Artifact::new(mapped)
        } else {
            limits.clone()
        };
        Ok(Self {
            loops: Artifact::new(loops),
            limits,
            changed,
        })
    }
}

type ClassifiedWalls = (Artifact<WallPaths>, Artifact<Vec<(Segment, WallBand)>>);

#[derive(Hash)]
pub(crate) struct SelectStarts {
    pub seam: Seam,
    pub gap_um: u32,
    pub direction: LoopDirection,
}
impl Stage for SelectStarts {
    type Input = ClassifiedWalls;
    type Output = WallStarts;
    const NAME: &'static str = "Wall starts";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "{:?} seam · {:.3} mm gap · {:?} winding",
            self.seam,
            self.gap_um as f64 / 1000.,
            self.direction
        )
    }
    fn run(&self, (walls, limits): &Self::Input) -> Result<WallStarts> {
        WallStarts::build(walls, limits, self.gap_um, self.direction, |_, ring| {
            let edge = (0..ring.len())
                .min_by_key(|&i| {
                    let [x, y] = ring[i];
                    (if self.seam == Seam::Rear { -y } else { y }, x)
                })
                .unwrap();
            (edge, ring[edge])
        })
    }
    fn bytes(out: &WallStarts) -> usize {
        size_of::<WallStarts>()
            + out.loops.capacity() * size_of::<WallStart>()
            + out.limits.capacity() * size_of::<(Segment, WallBand)>()
    }
}

#[derive(Hash)]
pub(crate) struct AlignedStarts {
    pub gap_um: u32,
    pub direction: LoopDirection,
}

impl Stage for AlignedStarts {
    type Input = (Artifact<ClassifiedWalls>, Artifact<Vec<Point>>);
    type Output = WallStarts;
    const NAME: &'static str = SelectStarts::NAME;
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        SelectStarts {
            seam: Seam::Aligned,
            direction: self.direction,
            gap_um: self.gap_um,
        }
        .settings()
    }

    fn run(&self, (classified, targets): &Self::Input) -> Result<WallStarts> {
        let (walls, limits) = &**classified;
        WallStarts::projected(walls, limits, targets, self.gap_um, self.direction)
    }

    fn bytes(out: &WallStarts) -> usize {
        SelectStarts::bytes(out)
    }
}

/// Resolve the seam on the canonical contour before projecting it onto
/// the refined path. A distant outer-wall target projected directly onto
/// a different inset chord could slide a long way along a shallow curve.
#[derive(Hash)]
pub(crate) struct ContourStarts(pub AlignedStarts);

impl Stage for ContourStarts {
    type Input = (
        Artifact<ClassifiedWalls>,
        Artifact<(Artifact<Vec<Point>>, Artifact<WallPaths>)>,
    );
    type Output = WallStarts;
    const NAME: &'static str = AlignedStarts::NAME;

    fn settings(&self) -> String {
        self.0.settings() + " · canonical contours"
    }

    fn run(&self, (classified, source): &Self::Input) -> Result<WallStarts> {
        let (walls, limits) = &**classified;
        let (targets, contours) = &**source;
        if targets.len() != contours.loops.len() {
            return Err("Seam target and contour counts differ".into());
        }
        if contours.loops.iter().any(|w| w.points.len() < 3) {
            return Err("Invalid seam contour".into());
        }
        let projected: Vec<_> = contours
            .loops
            .iter()
            .zip(targets.iter())
            .map(|(w, &target)| project(&w.points, target).1)
            .collect();
        WallStarts::projected(walls, limits, &projected, self.0.gap_um, self.0.direction)
    }

    fn bytes(out: &Self::Output) -> usize {
        AlignedStarts::bytes(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(points: &[Point]) -> Wall {
        Wall {
            points: points.to_vec(),
            depth: 0,
            width_um: 420,
        }
    }

    #[test]
    fn canonical_projection_limits_lateral_drift_on_a_refined_chord() {
        let contour = wall(&[[0, 0], [1000, 0], [1000, 1000], [0, 1000]]);
        let path = wall(&[[0, 0], [500, 10], [1000, 0], [1000, 1000], [0, 1000]]);
        let target = [200, -2000];
        let direct = project(&path.points, target).1;
        assert!(direct[0].abs_diff(200) > 10);
        let source = Artifact::new((
            Artifact::new(vec![target]),
            Artifact::new(WallPaths {
                loops: vec![contour],
            }),
        ));
        let classified = Artifact::new((
            Artifact::new(WallPaths { loops: vec![path] }),
            Artifact::default(),
        ));
        let starts = ContourStarts(AlignedStarts {
            gap_um: 0,
            direction: LoopDirection::Source,
        })
        .run(&(classified, source))
        .unwrap();
        assert_eq!(starts.loops[0].entry, [200, 4]);
    }

    #[test]
    fn projections_split_both_windings_and_map_each_rounded_piece_to_its_band() {
        let contour = wall(&[[0, 0], [1000, 333], [1000, 2000], [0, 2000]]);
        let hole = wall(&[[200, 500], [200, 900], [800, 900], [800, 500]]);
        let walls = WallPaths {
            loops: vec![contour, hole],
        };
        let partial = WallBand::Partial(2345);
        let limits = Artifact::new(vec![
            ([[0, 0], [1000, 333]], partial),
            ([[800, 500], [200, 500]], WallBand::Unsupported),
        ]);
        let targets = [[490, 197], [500, 300]];
        let starts = WallStarts::from_targets(&walls, &limits, &targets, 0).unwrap();
        assert_eq!(starts.loops[0].entry, [500, 167]);
        assert_eq!(starts.loops[1].entry, [500, 500]);
        assert_eq!(starts.loops[1].edge, 3);
        assert!(starts.changed);
        assert_eq!(starts.limits.len(), 4);
        for (i, start) in starts.loops.iter().enumerate() {
            let wall = &walls.loops[i];
            let edges: Vec<_> = start.pieces(wall).collect();
            assert_eq!(edges.len(), 5);
            assert!(edges.windows(2).all(|p| p[0][1] == p[1][0]));
            assert_eq!(edges[0][0], edges[4][1]);
            assert_eq!(edges[0][1], wall.points[(start.edge + 1) % 4]);
            assert_eq!(edges[4][0], wall.points[start.edge]);
            let split: Vec<_> = edges.iter().map(|e| e[0]).collect();
            assert_eq!(
                geometry::twice_area(&split).signum(),
                geometry::twice_area(&wall.points).signum()
            );
            for edge in [edges[0], edges[4]] {
                assert!(starts.limits.contains(&(edge, limits[i].1)));
            }
        }
        let trimmed = WallStarts::from_targets(&walls, &limits, &targets, 45).unwrap();
        assert_eq!(trimmed.limits.len(), 4);
        assert_eq!(trimmed.loops[1].exit, [545, 500]);
        for (i, start) in trimmed.loops.iter().enumerate() {
            let tail = start.pieces(&walls.loops[i]).last().unwrap();
            assert!(trimmed.limits.contains(&(tail, limits[i].1)));
            assert_eq!(tail[1], start.exit);
            assert_ne!(start.entry, start.exit);
        }
    }

    #[test]
    fn reversing_a_hole_keeps_its_seam_and_maps_bands_on_both_sides_of_a_split() {
        let hole = wall(&[[0, 0], [0, 2000], [1000, 2000], [1000, 0]]);
        let walls = WallPaths { loops: vec![hole] };
        let limits = Artifact::new(vec![
            ([[0, 0], [0, 2000]], WallBand::Span),
            ([[1000, 0], [0, 0]], WallBand::Partial(1750)),
        ]);
        let project = |target| {
            WallStarts::projected(
                &walls,
                &limits,
                &[target],
                60,
                LoopDirection::CounterClockwise,
            )
            .unwrap()
        };
        let split = project([500, -30]);
        let s = split.loops[0];
        assert!(s.reversed && split.changed);
        assert_eq!(
            (s.edge, s.entry, s.exit, s.segments),
            (3, [500, 0], [440, 0], 5)
        );
        assert_eq!(
            &**split.limits,
            &[
                ([[0, 0], [440, 0]], WallBand::Partial(1750)),
                ([[0, 2000], [0, 0]], WallBand::Span),
                ([[500, 0], [1000, 0]], WallBand::Partial(1750)),
            ]
        );
        let vertex = project([0, 0]);
        let s = vertex.loops[0];
        assert_eq!(
            (s.edge, s.entry, s.exit, s.segments),
            (0, [0, 0], [0, 60], 4)
        );
        assert_eq!(
            &**vertex.limits,
            &[
                ([[0, 0], [1000, 0]], WallBand::Partial(1750)),
                ([[0, 2000], [0, 60]], WallBand::Span),
            ]
        );
        assert!(geometry::twice_area(&walls.loops[0].points) < 0);
    }

    #[test]
    fn trim_past_the_split_across_rate_boundaries_without_reclosing_the_loop() {
        let walls = WallPaths {
            loops: vec![wall(&[
                [0, 0],
                [1000, 0],
                [1000, 800],
                [0, 800],
                [0, 300],
                [0, 60],
            ])],
        };
        let limits = Artifact::new(vec![
            ([[0, 0], [1000, 0]], WallBand::Partial(1750)),
            ([[0, 60], [0, 0]], WallBand::Unsupported),
            ([[0, 300], [0, 60]], WallBand::Span),
        ]);
        let choose = |gap| WallStarts::from_targets(&walls, &limits, &[[50, -30]], gap).unwrap();
        let cropped = choose(170);
        let start = cropped.loops[0];
        assert_eq!(
            (start.entry, start.exit, start.segments),
            ([50, 0], [0, 120], 5)
        );
        assert_eq!(
            &**cropped.limits,
            &[
                ([[0, 300], [0, 120]], WallBand::Span),
                ([[50, 0], [1000, 0]], WallBand::Partial(1750)),
            ]
        );
        for gap in [349, 350] {
            let exact = choose(gap);
            assert_eq!(exact.loops[0].exit, [0, 300]);
            assert_eq!(exact.loops[0].segments, 4);
            assert_eq!(exact.limits.len(), 1);
        }
        for gap in [0, 1, 49, 50, 51, 350, 3598, 3599, 3600, u32::MAX] {
            let path = choose(gap).loops[0];
            assert!(path.segments > 0);
            assert!(path.pieces(&walls.loops[0]).all(|[a, b]| a != b));
            if gap >= 3600 {
                assert_eq!(path, choose(0).loops[0]);
            }
        }
    }

    #[test]
    fn snap_to_outgoing_edges_including_wrap_and_reject_invalid_target_sets() {
        let mut walls = WallPaths {
            loops: vec![wall(&[[0, 0], [100, 0], [100, 100], [0, 100]])],
        };
        let targets = |walls: &WallPaths, points: &[Point]| {
            WallStarts::from_targets(walls, &Artifact::default(), points, 0)
        };
        for (point, edge) in [([0, 1], 0), ([99, 0], 1), ([100, 100], 2), ([-10, 110], 3)] {
            let out = targets(&walls, &[point]).unwrap();
            assert!(!out.changed);
            assert_eq!(out.loops[0].edge, edge);
            assert_eq!(out.loops[0].segments, 4);
        }
        let stale = Artifact::new(vec![([[0, 0], [99, 0]], WallBand::Unsupported)]);
        assert!(WallStarts::from_targets(&walls, &stale, &[[50, 0]], 10).is_err());
        assert!(targets(&walls, &[]).is_err());
        assert!(targets(&walls, &[[0, 0], [1, 1]]).is_err());
        walls.loops[0].points.push([0, 0]);
        assert!(targets(&walls, &[[0, 0]]).is_err());
        walls.loops[0].points.clear();
        assert!(targets(&walls, &[[0, 0]]).is_err());
    }
}
