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

/// Lines of the top or the bottom of an object. Each run is a stroke.
#[derive(Hash)]
pub struct SkinPaths {
    pub runs: Vec<SkinRun>,
    pub segments: Vec<Segment>,
}
#[derive(Hash)]
pub struct SkinRun {
    /// The rows of a top surface that are one stroke of Studio have the same number. It moves from
    /// one to the next without material.
    pub pass: usize,
    /// Of its segments. It starts where the run before ends.
    pub end: usize,
    pub width_um: i64,
}
impl SkinPaths {
    /// The segments of a run, and how wide they are.
    pub fn run(&self, index: usize) -> (&[Segment], i64) {
        let start = index.checked_sub(1).map_or(0, |before| self.runs[before].end);
        let run = &self.runs[index];
        (&self.segments[start..run.end], run.width_um)
    }

    pub fn edges(&self) -> impl Iterator<Item = (Segment, i64)> + '_ {
        (0..self.runs.len()).flat_map(|index| {
            let (segments, width) = self.run(index);
            segments.iter().map(move |&segment| (segment, width))
        })
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<SkinPaths>()
            + self.runs.capacity() * size_of::<SkinRun>()
            + self.segments.capacity() * size_of::<Segment>()
    }
}

/// Solid infill.
#[derive(Default, Clone, Debug, Hash, PartialEq, Eq)]
pub struct SolidPaths {
    pub paths: Vec<SolidPath>,
}
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct SolidPath {
    pub points: Ring,
    /// Of each edge.
    pub widths_um: Vec<i64>,
    /// Whether an edge has nothing below. It is as slow as a bridge.
    pub floating: Vec<bool>,
    /// Part of a vertical shell over sparse infill, which has a speed of its own.
    pub vertical: bool,
}
impl SolidPath {
    pub fn segments(&self) -> impl Iterator<Item = (Segment, i64)> + '_ {
        self.points.array_windows().copied().zip(self.widths_um.iter().copied())
    }
}
impl SolidPaths {
    pub(crate) fn bytes(&self) -> usize {
        let own = |p: &SolidPath| {
            p.points.capacity() * size_of::<Point>()
                + p.widths_um.capacity() * size_of::<i64>()
                + p.floating.capacity()
        };
        self.paths.capacity() * size_of::<SolidPath>() + self.paths.iter().map(own).sum::<usize>()
    }
}

#[derive(Hash, Debug, PartialEq, Eq)]
pub struct SparsePaths {
    pub width_um: i64,
    /// Open lines with the turns between their rows.
    pub chains: Vec<Ring>,
}
impl SparsePaths {
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        self.chains.iter().flat_map(|p| p.array_windows().copied())
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<SparsePaths>()
            + self.chains.capacity() * size_of::<Ring>()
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
    pub paths: Vec<BridgePath>,
}
impl BridgeLines {
    pub fn segments(&self) -> impl Iterator<Item = (Segment, i64)> + '_ {
        self.paths
            .iter()
            .flat_map(|p| p.points.array_windows().map(|&s| (s, p.width_um)))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Studio adapts the width of top lines to each area.
    #[test]
    fn edges_have_the_width_of_their_run() {
        let runs = [(1, 426), (3, 430)];
        let runs = runs.map(|(end, width_um)| SkinRun { pass: 0, end, width_um }).into();
        let skin = SkinPaths { runs, segments: vec![[[0, 0], [1, 0]]; 3] };
        assert_eq!(skin.edges().map(|(_, width)| width).collect::<Vec<_>>(), [426, 430, 430]);
        assert_eq!([0, 1].map(|index| skin.run(index).0.len()), [1, 2]);
    }
}
