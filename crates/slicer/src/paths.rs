//! The strokes of an object on a layer, in whole micrometres.
use crate::{Fill, MoveKind, Point, Ring, Segment};

/// A loop, or a piece of one between two jumps. It starts where the nozzle does.
#[derive(Clone, Hash)]
pub struct Wall {
    pub width_um: i64,
    /// Zero for an outer wall.
    pub depth: u8,
    pub points: Ring,
    /// Whether it goes back to its first point. Most walls leave a gap at the seam.
    pub closed: bool,
}
impl Wall {
    /// In the order of the print.
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        let back = self.closed.then(|| [self.points[self.points.len() - 1], self.points[0]]);
        self.points.array_windows().copied().chain(back)
    }
}
#[derive(Clone, Hash)]
pub struct WallPaths {
    pub loops: Vec<Wall>,
}
impl WallPaths {
    pub(crate) fn bytes(&self) -> usize {
        size_of::<WallPaths>()
            + self.loops.capacity() * size_of::<Wall>()
            + self.loops.iter().map(|w| w.points.capacity() * size_of::<Point>()).sum::<usize>()
    }
}

/// The parts of walls that are as thick as a bridge, because nothing is below them.
#[derive(Default, Hash)]
pub struct WallBeads {
    /// Sorted.
    pub segments: Vec<Segment>,
    pub width_um: i64,
}
impl WallBeads {
    /// What the nozzle does on a segment of a wall, and how wide the line gets.
    pub(crate) fn strand(&self, wall: &Wall, segment: Segment) -> (MoveKind, i64) {
        let depth = wall.depth;
        if self.segments.binary_search(&segment).is_ok() {
            (MoveKind::OverhangWall { depth }, self.width_um)
        } else {
            (MoveKind::Wall { depth }, wall.width_um)
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<WallBeads>() + self.segments.capacity() * size_of::<Segment>()
    }
}

/// Lines whose width can change: gap fill, walls too thin for a loop, and brims.
#[derive(Default, Hash, Clone, Debug, PartialEq, Eq)]
pub struct GapPaths {
    pub paths: Vec<GapPath>,
}
#[derive(Hash, Clone, Debug, PartialEq, Eq)]
pub struct GapPath {
    /// `Fill::Gap`, `Fill::ThinWall` or `Fill::Brim`.
    pub fill: Fill,
    /// A loop of Studio, also if it leaves a gap at the seam.
    pub from_loop: bool,
    pub points: Ring,
    /// Of each edge.
    pub widths_um: Vec<i64>,
}
impl GapPath {
    pub fn segments(&self) -> impl Iterator<Item = (Segment, i64)> + '_ {
        self.points.array_windows().copied().zip(self.widths_um.iter().copied())
    }
}
impl GapPaths {
    pub(crate) fn bytes(&self) -> usize {
        let own = |p: &GapPath| {
            p.points.capacity() * size_of::<Point>() + p.widths_um.capacity() * size_of::<i64>()
        };
        self.paths.capacity() * size_of::<GapPath>() + self.paths.iter().map(own).sum::<usize>()
    }
}

/// One uniform-width, continuous skin stroke. Runs partition the edge array
/// in traversal order, so the preview and the emitter consume the same edges.
#[derive(Hash)]
pub struct SkinRun {
    /// Connected strokes in this monotonic pass keep their relative order.
    pub pass: usize,
    pub end: usize,
    pub width_um: i64,
}
#[derive(Hash)]
pub struct InfillPaths {
    /// Empty for unconnected clips, where each segment is a separate stroke.
    pub runs: Vec<SkinRun>,
    pub width_um: i64,
    pub segments: Vec<Segment>,
}
impl InfillPaths {
    pub fn run(&self, index: usize) -> (&[Segment], i64) {
        if self.runs.is_empty() {
            return (std::slice::from_ref(&self.segments[index]), self.width_um);
        }
        let start = if index == 0 {
            0
        } else {
            self.runs[index - 1].end
        };
        let run = &self.runs[index];
        (&self.segments[start..run.end], run.width_um)
    }
    pub fn edges(&self) -> impl Iterator<Item = (Segment, i64)> + '_ {
        let mut group = 0;
        self.segments.iter().enumerate().map(move |(i, &s)| {
            if self.runs.get(group).is_some_and(|r| r.end == i) {
                group += 1;
            }
            (
                s,
                self.runs.get(group).map_or(self.width_um, |r| r.width_um),
            )
        })
    }
    pub(crate) fn stroke(&self, index: usize) -> (&[Point], i64) {
        // Areas of one layer may have lines of their own width.
        let run = self.runs.partition_point(|run| run.end <= index);
        (&self.segments[index], self.runs.get(run).map_or(self.width_um, |run| run.width_um))
    }
    pub(crate) fn bytes(&self) -> usize {
        size_of::<InfillPaths>()
            + self.runs.capacity() * size_of::<SkinRun>()
            + self.segments.capacity() * size_of::<Segment>()
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct SolidPath {
    pub points: Ring,
    /// Empty for a uniform line. Otherwise indexed like `floating`, one
    /// value per original edge even when traversed in reverse.
    pub widths_um: Vec<i64>,
    pub width_um: i64,
    /// An independent fill component. Its passes move as an ordered unit.
    /// A projected skin without component information keeps its fixed order.
    pub component: Option<usize>,
    /// Opaque layer-local ID for the strip, transverse fill or raster
    /// that produced these strokes. Ordering cannot cross a pass boundary.
    pub pass: usize,
    /// An internal component overlapping lower sparse fill has its own rate.
    pub vertical: bool,
    /// A monotonic pass has fixed stroke order and direction, including
    /// the first and last fragments when routing adjacent islands.
    pub monotonic: bool,
    /// The source contour was closed before leaving the nozzle-sized seam gap.
    pub from_loop: bool,
    /// Edge indices for bridge speed. A speed change never breaks a chain.
    pub floating: Vec<bool>,
}
impl SolidPath {
    pub fn edge_width_um(&self, edge: usize) -> i64 {
        if self.widths_um.is_empty() {
            self.width_um
        } else {
            self.widths_um[edge]
        }
    }

    pub(crate) fn segments(&self) -> impl Iterator<Item = (crate::Segment, i64)> + '_ {
        self.points
            .array_windows()
            .enumerate()
            .map(|(i, &s)| (s, self.edge_width_um(i)))
    }
}

#[derive(Default, Clone, Debug, Hash, PartialEq, Eq)]
pub struct SolidPaths {
    pub paths: Vec<SolidPath>,
    /// Multi-bead components where shorter transverse spans replaced loops.
    pub transverse_islands: usize,
}
impl SolidPaths {
    pub(crate) fn bytes(&self) -> usize {
        self.paths.capacity() * size_of::<SolidPath>()
            + self
                .paths
                .iter()
                .map(|p| {
                    p.points.capacity() * size_of::<Point>()
                        + p.floating.capacity()
                        + p.widths_um.capacity() * size_of::<i64>()
                })
                .sum::<usize>()
    }
}

#[derive(Hash, Debug, PartialEq, Eq)]
pub struct ConnectedInfill {
    pub width_um: i64,
    /// Open polylines. Each consecutive pair is an extrusion, including turns.
    pub chains: Vec<Vec<Point>>,
    /// Count links explicitly. Grazing clips without inner crossings are skipped.
    pub turns: usize,
}
impl ConnectedInfill {
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        self.chains.iter().flat_map(|p| p.array_windows().copied())
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<ConnectedInfill>()
            + self.chains.capacity() * size_of::<Vec<Point>>()
            + self.chains.iter().map(|p| p.capacity() * size_of::<Point>()).sum::<usize>()
    }
}

#[derive(Clone, Hash)]
pub struct BridgePath {
    pub points: Ring,
    pub width_um: i64,
}
#[derive(Clone, Default, Hash)]
pub struct BridgeLines {
    /// Each chain has one fitted width. Routing may reverse a whole chain.
    pub paths: Vec<BridgePath>,
}
impl BridgeLines {
    pub fn segments(&self) -> impl Iterator<Item = (crate::Segment, i64)> + '_ {
        self.paths
            .iter()
            .flat_map(|p| p.points.array_windows().map(|&s| (s, p.width_um)))
    }
    pub(crate) fn stroke(&self, i: usize) -> (&[Point], i64) {
        let path = &self.paths[i];
        (&path.points, path.width_um)
    }
    pub(crate) fn bytes(&self) -> usize {
        self.paths.capacity() * size_of::<BridgePath>()
            + self
                .paths
                .iter()
                .map(|p| p.points.capacity() * size_of::<Point>())
                .sum::<usize>()
    }
}
