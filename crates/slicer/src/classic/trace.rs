// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, VariableWidth.cpp and ShortestPath.cpp.
//! Separate the deposited paths from the positions known to the Studio
//! search before rounding. Filtering preserves their correspondence.
use super::{GapPath, GapPaths, axis::WorkingChain};
use crate::{Point, bead::{self, BeadShape}, geometry::FinePolygons};
use pipeline::Artifact;

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub(crate) struct NativeRun {
    /// Seed order, 10 nm units. Only used for nearest-neighbour searches.
    pub start: [i64; 2],
    pub end: [i64; 2],
}

#[derive(Clone, Hash)]
enum Anchor {
    /// First point of the closed path before seam clipping, in µm.
    Loop(Point),
    Open(Vec<NativeRun>),
    Thin,
}

#[derive(Default, Hash)]
pub(crate) struct GapAnchors(Vec<Anchor>);

impl GapAnchors {
    pub(crate) fn loop_anchor(&self, index: usize) -> Option<Point> {
        match self.0.get(index)? {
            Anchor::Loop(p) => Some(*p),
            _ => None,
        }
    }

    pub(crate) fn open_runs(&self, index: usize) -> Option<&[NativeRun]> {
        match self.0.get(index)? {
            Anchor::Open(runs) => Some(runs),
            _ => None,
        }
    }
}

#[derive(Hash, Clone)]
pub struct GapTrace {
    /// Only this projection enters wall coverage, motion and validation.
    pub geometry: Artifact<GapPaths>,
    pub(crate) anchors: Artifact<GapAnchors>,
}

impl GapTrace {
    pub fn open_run_count(&self) -> usize {
        self.anchors
            .0
            .iter()
            .map(|anchor| match anchor {
                Anchor::Open(runs) => runs.len(),
                _ => 0,
            })
            .sum()
    }

    pub(super) fn bytes(&self) -> usize {
        self.geometry.bytes()
            + self.anchors.0.capacity() * size_of::<Anchor>()
            + self
                .anchors
                .0
                .iter()
                .map(|anchor| match anchor {
                    Anchor::Open(runs) => runs.capacity() * size_of::<NativeRun>(),
                    _ => 0,
                })
                .sum::<usize>()
    }

    pub(super) fn filtered(&self, minimum_um: u32) -> Self {
        if minimum_um == 0 {
            return self.clone();
        }
        let mut selected = Builder::default();
        for (path, key) in self.geometry.paths.iter().zip(&self.anchors.0) {
            if path.fill == crate::Fill::ThinWall || path.length_um() >= f64::from(minimum_um) {
                selected.push(path.clone(), key.clone());
            }
        }
        selected.finish()
    }
}

/// Only rounded beads depend on the physical layer height. The correction
/// for offsetting polygons has already lost a fraction of a working unit.
#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub(super) enum GapBead {
    Rectangular,
    Rounded(u32),
}

impl GapBead {
    pub(super) fn new(shape: BeadShape, height_um: u32) -> Self {
        match shape {
            BeadShape::Rectangular => Self::Rectangular,
            BeadShape::Rounded => Self::Rounded(height_um),
        }
    }

    fn width_um(self, spacing: f64) -> i64 {
        // VariableWidth.cpp uses unscale<float>(w) before adding the
        // rounded ends in mm. Project once, after Flow::with_width.
        let units = FinePolygons::UNITS_PER_UM as f64;
        let width = match self {
            Self::Rectangular => spacing / units,
            Self::Rounded(height_um) => {
                let spacing_mm = spacing as f32 * (1. / (1000. * units)) as f32;
                let height_mm = height_um as f32 / 1000.;
                let ends = (1. - std::f64::consts::FRAC_PI_4) as f32;
                f64::from(spacing_mm + height_mm * ends) * 1000.
            }
        };
        width.round().max(1.) as i64
    }
}

#[derive(Default)]
pub(super) struct Builder {
    geometry: GapPaths,
    anchors: GapAnchors,
}

impl Builder {
    fn push(&mut self, path: GapPath, anchor: Anchor) {
        self.geometry.paths.push(path);
        self.anchors.0.push(anchor);
    }

    pub(super) fn thin(&mut self, path: GapPath) {
        let anchor = if path.from_loop {
            Anchor::Loop(path.points[0])
        } else {
            Anchor::Thin
        };
        self.push(path, anchor);
    }

    pub(super) fn perimeter(&mut self, WorkingChain(mut samples): WorkingChain, bead: GapBead) {
        // MedialAxis::build prepends the backward arm, Graph::grow
        // appends it. Width grouping must see the original seed order.
        samples.reverse();
        let mut path = Strand::default();
        bead::width_runs(&samples, bead::WidthGrid::Working, |run, spacing| {
            let start = project(run[0]);
            if path.points.last().is_some_and(|&p| p != start) {
                // A discarded sub-epsilon run can straddle a rounding
                // boundary. Do not invent a bead connecting its ends.
                self.commit(std::mem::take(&mut path));
            }
            path.append(run, bead.width_um(spacing));
        });
        self.commit(path);
    }

    fn commit(&mut self, strand: Strand) {
        if strand.widths_um.is_empty() {
            return;
        }
        let from_loop = strand.points.first() == strand.points.last();
        let mut path = GapPath {
            from_loop,
            fill: crate::Fill::Gap,
            points: strand.points,
            widths_um: strand.widths_um,
            equal_width_breaks: if from_loop { vec![] } else { strand.breaks },
        };
        // Keep the search runs in seed order. The physical geometry
        // follows the same reversible order as the other Classic paths.
        path.reverse();
        let anchor = if from_loop {
            Anchor::Loop(path.points[0])
        } else {
            debug_assert_eq!(strand.runs.len(), path.width_runs().count());
            Anchor::Open(strand.runs)
        };
        self.push(path, anchor);
    }

    pub(super) fn finish(self) -> GapTrace {
        GapTrace {
            geometry: Artifact::new(self.geometry),
            anchors: Artifact::new(self.anchors),
        }
    }
}

fn project(point: [i64; 2]) -> Point {
    point.map(|x| (x as f64 / FinePolygons::UNITS_PER_UM as f64).round() as i64)
}

#[derive(Default)]
struct Strand {
    points: Vec<Point>,
    widths_um: Vec<i64>,
    breaks: Vec<usize>,
    runs: Vec<NativeRun>,
}

impl Strand {
    fn append(&mut self, run: &[Point], width: i64) {
        for &native in run {
            let point = project(native);
            if self.points.last() != Some(&point) {
                self.points.push(point);
            }
        }
        // Never put a search key into a tour when all of the run's
        // edges vanished on projection to the printer path grid.
        let first = self.widths_um.len();
        if self.points.len() == first + 1 {
            return;
        }
        if self.widths_um.last() == Some(&width) {
            self.breaks.push(first);
        }
        self.widths_um.resize(self.points.len() - 1, width);
        self.runs.push(NativeRun {
            start: run[0],
            end: *run.last().unwrap(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bead::Sample;

    const BEAD: GapBead = GapBead::Rounded(200);

    #[test]
    fn only_the_final_width_is_rounded_on_the_printer_grid() {
        let bead = |height| GapBead::new(BeadShape::Rounded, height);
        // 390.55 + 42.920... rounds down, 390.55 + 43.134... rounds up.
        // Rounding pitch and spacing independently would give 434 for both.
        assert_eq!(bead(200).width_um(39_055.), 433);
        assert_eq!(bead(201).width_um(39_055.), 434);
        assert_ne!(bead(200), bead(201));
        let flat = |height| GapBead::new(BeadShape::Rectangular, height);
        assert_eq!(flat(200).width_um(39_055.), 391);
        assert_eq!(flat(200), flat(201));
    }

    fn line(start: i64, end: i64) -> WorkingChain {
        WorkingChain(
            [end, start]
                .map(|x| Sample {
                    p: [x, 0],
                    spacing: 39_000.,
                })
                .to_vec(),
        )
    }

    #[test]
    fn a_submicron_boundary_moves_only_the_search_key() {
        let trace = |x| {
            let mut out = Builder::default();
            out.perimeter(line(x, 100_000), BEAD);
            out.finish()
        };
        let a = trace(0);
        let b = trace(1);
        assert_eq!(a.geometry.fingerprint(), b.geometry.fingerprint());
        assert_ne!(a.anchors.fingerprint(), b.anchors.fingerprint());
        assert_eq!(b.anchors.open_runs(0).unwrap()[0].start, [1, 0]);
        assert_eq!(b.geometry.paths[0].points, [[1000, 0], [0, 0]]);
    }

    #[test]
    fn filtering_and_quantization_keep_keys_on_the_original_strands() {
        let mut out = Builder::default();
        out.perimeter(line(-40, 40), BEAD); // one collapsed run
        out.perimeter(line(0, 50_000), BEAD);
        out.perimeter(line(100_018, 400_023), BEAD);
        out.perimeter(
            WorkingChain(
                [[1, 0], [0, 100_000], [100_000, 0], [1, 0]]
                    .map(|p| Sample {
                        p,
                        spacing: 31_000.,
                    })
                    .to_vec(),
            ),
            BEAD,
        );
        let all = out.finish();
        assert_eq!(all.open_run_count(), 2);
        let kept = all.filtered(1000);
        assert_eq!(kept.geometry.paths.len(), 2);
        assert_eq!(kept.open_run_count(), 1);
        assert_eq!(
            kept.anchors.open_runs(0).unwrap(),
            [NativeRun {
                start: [100_018, 0],
                end: [400_023, 0]
            }]
        );
        assert_eq!(kept.anchors.loop_anchor(1), Some([0, 0]));
        assert!(kept.anchors.open_runs(1).is_none());
    }

    #[test]
    fn steep_taper_subdivides_before_rounding_the_positions() {
        let mut out = Builder::default();
        let chain = [(100_049, 25_000.), (-100_048, 37_000.)]
            .map(|(x, spacing)| Sample { p: [x, 0], spacing })
            .to_vec();
        out.perimeter(WorkingChain(chain), BEAD);
        let traced = out.finish();
        let keys = traced.anchors.open_runs(0).unwrap();
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0].end, [-33_349, 0]);
        assert_eq!(keys[1].end, [33_350, 0]);
        assert_eq!(
            traced.geometry.paths[0].points,
            [[1000, 0], [334, 0], [-333, 0], [-1000, 0]]
        );
        assert_eq!(traced.geometry.paths[0].widths_um, [313, 353, 393]);
    }
}
