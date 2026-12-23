// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-20, of the single-line, non-monotonic rectilinear
//! sweep in Bambu Studio v02.09.02.62, based on PrusaSlicer and Slic3r.
//! https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp
//!
//! The Infill port supplies object-aligned, clipped scanlines. Here we
//! intersect those rows with two offsets and walk the contour graph.
//! Insets and crossings stay on the working grid through fitting.
//! Extrusion chains use object-local micrometres. Whole-chain routing,
//! machine policy and G-code are independent downstream stages.
mod fit;
mod sweep;
pub(crate) use sweep::{
    BridgeGrid, RowBoundary, SparseGrid, bridge_turns, fitted_turns, solid_turns,
};

use crate::{
    Density, InfillPaths, Point, Regions, Segment, WallPaths,
    geometry::{FinePolygons, FineRegions},
    stages::Rectilinear,
};
use pipeline::{Artifact, LayerPort, Result, Stage};

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum InfillConnections {
    /// Studio contour walk with our additional dense-fill link limit.
    #[default]
    Studio,
    /// Preserve the original clipped strokes without constructing a graph.
    Separate,
    /// Local override of the contour length limit, in micrometres.
    Limited(u32),
}

impl InfillConnections {
    pub fn limit_um(self) -> Option<u32> {
        match self {
            Self::Studio => None,
            Self::Separate => Some(0),
            Self::Limited(um) => Some(um),
        }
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

    pub(crate) fn ends(&self, index: usize) -> Segment {
        let path = &self.chains[index];
        [path[0], path[path.len() - 1]]
    }
}

#[derive(Hash)]
pub(crate) struct ConnectInfill {
    pub settings: InfillConnections,
    pub grid: Rectilinear,
    pub correction: Option<crate::classic::PitchCorrection>,
    pub overlap_um: i64,
    pub deviation_um: u32,
}

/// Reused by the contour walk and the next layer's bridge angle vote.
/// The two insets depend on pitch and fill area, independent of direction,
/// link length, wall simplification and the order of the finished paths.
#[derive(Hash)]
pub struct SparseContours {
    /// Both contours use Classic detail, possibly with the retained shell cut.
    pub classic_boundary: bool,
    /// Some when we can replay the shell cut. The flag denotes priority
    /// clipping by the preceding internal solid group.
    pub solid_first: Option<bool>,
    outer: FineRegions,
    pub(crate) inner: Artifact<FineRegions>,
}

impl SparseContours {
    /// Counts for the Slices inspector, before projection to paths.
    pub fn rings(&self) -> (usize, usize) {
        (
            self.outer.working_rings().len(),
            self.inner.working_rings().len(),
        )
    }
    pub fn turns_fingerprint(&self) -> pipeline::Fingerprint {
        self.inner.fingerprint()
    }

    /// Project only the selected layer for inspection. Keep the two
    /// boundaries distinct even when an island has no viable return.
    pub fn free_end_edges(&self) -> impl Iterator<Item = Segment> + '_ {
        Self::project(&self.outer)
    }

    pub fn turn_edges(&self) -> impl Iterator<Item = Segment> + '_ {
        Self::project(&self.inner)
    }

    fn project(boundary: &FineRegions) -> impl Iterator<Item = Segment> + '_ {
        boundary
            .working_rings()
            .iter()
            .flat_map(|r| crate::geometry::edges(r))
            .map(|s| s.map(|p| p.map(|x| Inset::um(x).round() as i64)))
            .filter(|[a, b]| a != b)
    }
}

#[derive(Hash)]
struct Inset {
    outer: i64,
    core: i64,
}

impl Inset {
    fn um(distance: i64) -> f64 {
        distance as f64 / FinePolygons::UNITS_PER_UM as f64
    }
}

#[derive(Clone, Hash)]
enum Boundary {
    Object(Artifact<Regions>),
    Classic(Artifact<FineRegions>),
    Shell {
        cut: Artifact<crate::shell::ShellCut>,
        solid_first: bool,
        after_promotion: Option<Artifact<Regions>>,
    },
}

/// A fine outline is valid only for the precise output of the stage that
/// produced its object-grid mask. A later skin, pocket or bridge cut wins.
#[derive(Clone, Hash)]
pub(super) struct Outline {
    mask: Artifact<Regions>,
    boundary: Boundary,
}

impl Outline {
    pub(super) fn build(
        interior: &LayerPort<Regions>,
        classic: &LayerPort<FineRegions>,
    ) -> LayerPort<Self> {
        interior
            .zip(classic)
            .derive("Classic sparse source", |(mask, detail)| Self {
                mask: mask.clone(),
                boundary: Boundary::Classic(detail.clone()),
            })
    }

    pub(super) fn with_shell(
        source: &LayerPort<Self>,
        shell: &crate::ShellBranch,
        faces: &LayerPort<crate::FillAreas>,
        priority: &LayerPort<bool>,
    ) -> LayerPort<Self> {
        // With no exposed top, Faces can only remove entire sparse pockets
        // by promoting them to internal solid. Test the actual input here,
        // before any downstream bridge or rim has changed its ownership.
        let promotion =
            shell
                .areas
                .zip(faces)
                .derive("Sparse pocket promotion", |(before, after)| {
                    (before.top.is_empty()
                        && before.sparse.fingerprint() != after.sparse.fingerprint())
                    .then(|| after.sparse.clone())
                });
        source
            .zip(&shell.partition)
            .zip(&priority.zip(&promotion))
            .derive("Reinforced sparse source", |(source, detail)| {
                let (original, partition) = &**source;
                let Some(cut) = &partition.sparse_cut else {
                    return (**original).clone();
                };
                let (first, promoted) = &**detail;
                Self {
                    mask: promoted.as_ref().unwrap_or(&partition.sparse).clone(),
                    boundary: Boundary::Shell {
                        cut: cut.clone(),
                        solid_first: **first,
                        after_promotion: (**promoted).clone(),
                    },
                }
            })
    }

    fn for_mask(&self, mask: &Artifact<Regions>) -> Boundary {
        if !mask.is_empty() && mask.fingerprint() == self.mask.fingerprint() {
            self.boundary.clone()
        } else {
            Boundary::Object(mask.clone())
        }
    }
}

impl Stage for Inset {
    type Input = Boundary;
    type Output = SparseContours;
    const NAME: &'static str = "Sparse contours";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "Free ends {:.2} µm · turns {:.2} µm · 10 nm grid",
            Self::um(self.outer),
            Self::um(self.core)
        )
    }
    fn run(&self, boundary: &Boundary) -> Result<SparseContours> {
        let area = match boundary {
            Boundary::Object(area) => FinePolygons::new(area),
            Boundary::Classic(area) => area.polygons(),
            Boundary::Shell {
                cut,
                solid_first,
                after_promotion,
            } => {
                let domain = cut.domain.polygons();
                let stencil = cut.stencil.polygons();
                let sparse = domain.difference(&stencil)?;
                let (sparse, promoted) = if let Some(mask) = after_promotion {
                    let Some((kept, added)) = sparse.grid().partition_components(mask)? else {
                        return self.run(&Boundary::Object(mask.clone()));
                    };
                    (kept.polygons(), Some(added))
                } else {
                    (sparse, None)
                };
                // LayerRegion.cpp:897–913, then Fill.cpp:458–471. Union
                // the promoted islands with the actual solid intersection.
                // Reconstructing it by subtraction can leave extra spikes.
                if *solid_first {
                    let mut solid = domain.intersection(&stencil)?;
                    if let Some(added) = promoted {
                        solid = solid.union(&added.polygons())?;
                    }
                    sparse.difference(&solid.safety_scan()?)?
                } else {
                    sparse
                }
            }
        };
        // ExPolygonWithOffset uses Clipper 6 miter joins for both insets.
        // On a shallow edge even a single tick can break a contour tie.
        let outer = area.miter(-Self::um(self.outer))?;
        let inner = outer.miter(-Self::um(self.core - self.outer))?;
        Ok(SparseContours {
            classic_boundary: !matches!(boundary, Boundary::Object(_)),
            solid_first: match boundary {
                Boundary::Shell { solid_first, .. } => Some(*solid_first),
                _ => None,
            },
            outer: outer.grid(),
            inner: Artifact::new(inner.grid()),
        })
    }
    fn bytes(out: &SparseContours) -> usize {
        size_of::<SparseContours>() + out.outer.bytes() + out.inner.bytes()
    }
}

/// A walk selected on the two offsets before simplification, as used
/// for bridge direction and shell start scoring. The fallback endpoints
/// are part of the artifact. Two equal paths can have different anchors.
#[derive(Hash)]
pub struct SparseWalk {
    /// True if turns were selected before projection to the object grid.
    pub on_lattice: bool,
    pub paths: Artifact<ConnectedInfill>,
    returns: Vec<Return>,
    // The projected paths above remain the independent input for routing
    // and seams. Only Fit consumes the original crossings and free ends.
    native: Option<Box<NativeWalk>>,
}

#[derive(Hash)]
struct NativeWalk {
    paths: ConnectedInfill,
    returns: Vec<Return>,
    frame: RowFrame,
}

#[derive(Clone, Copy, Hash)]
struct RowFrame {
    across: usize,
    shift: i64,
}

#[derive(Hash, Clone, Copy)]
struct Return {
    chain: usize,
    first: usize,
    last: usize,
    anchors: Segment,
}

impl SparseWalk {
    /// Ordered pairs of free ends restored if a whole turn is vetoed.
    pub fn anchors(&self) -> impl Iterator<Item = (usize, Segment)> + '_ {
        self.returns.iter().map(|r| (r.chain, r.anchors))
    }
}

/// No printed walls or guard settings enter this cache key.
#[derive(Hash)]
struct Walk {
    max_step: i64,
    limit_um: Option<u32>,
    inset: i64,
    line: crate::bead::Line,
}

impl Stage for Walk {
    type Input = (
        Artifact<InfillPaths>,
        Option<Artifact<SparseContours>>,
        Option<SparseGrid>,
    );
    const VERSION: u32 = 3;
    type Output = SparseWalk;
    const NAME: &'static str = "Sparse walk";
    fn settings(&self) -> String {
        let cap = self.limit_um.map_or_else(
            || "uncapped".into(),
            |v| format!("≤ {:.3} mm", v as f64 / 1000.),
        );
        format!("Contour turns {cap} · before clearance")
    }
    fn run(&self, (lines, bounds, grid): &Self::Input) -> Result<Self::Output> {
        if let (Some(contours), Some(grid)) = (bounds, grid)
            && let Some(walk) = grid.printed(contours, lines)
        {
            return Ok(walk);
        }
        let mut returns = Vec::new();
        let paths = match bounds {
            Some(contours) => sweep::walk_sparse(self, lines, contours, None, Some(&mut returns))?,
            None => SeparateStrokes.run(lines)?,
        };
        Ok(SparseWalk {
            on_lattice: false,
            native: None,
            paths: Artifact::new(paths),
            returns,
        })
    }
    fn bytes(out: &SparseWalk) -> usize {
        size_of::<SparseWalk>()
            + ConnectInfill::bytes(&out.paths)
            + out.returns.capacity() * size_of::<Return>()
            + out.native.as_ref().map_or(0, |raw| {
                size_of::<NativeWalk>() - size_of::<ConnectedInfill>()
                    + ConnectInfill::bytes(&raw.paths)
                    + raw.returns.capacity() * size_of::<Return>()
            })
    }
}

type Bounds = Artifact<(Artifact<SparseContours>, Artifact<WallPaths>)>;

pub(crate) struct SparseLines {
    pub clips: LayerPort<InfillPaths>,
    pub connected: LayerPort<ConnectedInfill>,
    pub walk: Option<LayerPort<SparseWalk>>,
    pub contours: Option<LayerPort<SparseContours>>,
}

impl ConnectInfill {
    pub fn build(
        clips: &LayerPort<InfillPaths>,
        area: &LayerPort<Regions>,
        walls: Option<&LayerPort<WallPaths>>,
        outline: Option<&LayerPort<Outline>>,
        lattice: Option<&LayerPort<SparseGrid>>,
        [first, rest]: [Self; 2],
    ) -> SparseLines {
        if rest.settings == InfillConnections::Separate {
            return SparseLines {
                clips: clips.clone(),
                connected: clips.map(SeparateStrokes),
                walk: None,
                contours: None,
            };
        }
        // A single stroke still needs both offsets. Only empty layers
        // can ignore the boundary and simplified walls altogether.
        let demanded = area.zip(clips).derive("Contour demand", |(area, clips)| {
            if clips.segments.is_empty() {
                Artifact::default()
            } else {
                area.clone()
            }
        });
        let boundary = if let Some(outline) = outline {
            demanded
                .select("Sparse boundary", |r| r)
                .zip(outline)
                .derive("Sparse outline", |(mask, source)| source.for_mask(mask))
        } else {
            demanded.derive("Sparse outline", |mask| Boundary::Object(mask.clone()))
        };
        let contours = boundary.map_first(first.inset(), rest.inset());
        let Some(walls) = walls else {
            let active = clips
                .zip(&contours)
                .derive("Walk candidates", |(paths, contours)| {
                    (
                        paths.clone(),
                        (!paths.segments.is_empty()).then(|| contours.clone()),
                    )
                });
            let work = if let Some(grid) = lattice {
                active.zip(grid).derive("Walk lattice", |(input, grid)| {
                    (
                        input.0.clone(),
                        input.1.clone(),
                        input.1.is_some().then_some(**grid),
                    )
                })
            } else {
                active.derive("Walk grid", |input| {
                    (input.0.clone(), input.1.clone(), None)
                })
            };
            let walk = work.map_first(first.walk(), rest.walk());
            return SparseLines {
                clips: clips.clone(),
                connected: walk.select("Contour paths", |w| &w.paths),
                walk: Some(walk),
                contours: Some(contours),
            };
        };
        let connected = clips
            .zip(&contours.zip(walls))
            .derive("Turn candidates", |(paths, bounds)| {
                (
                    paths.clone(),
                    (!paths.segments.is_empty()).then(|| bounds.clone()),
                )
            })
            .map_first(first, rest);
        SparseLines {
            clips: clips.clone(),
            connected,
            walk: None,
            contours: Some(contours),
        }
    }
}

// With turns disabled, even lazy requests for just the chains need only
// the clips. In particular there is no edge to wall simplification.
#[derive(Hash)]
struct SeparateStrokes;

impl Stage for SeparateStrokes {
    type Input = InfillPaths;
    type Output = ConnectedInfill;
    const NAME: &'static str = ConnectInfill::NAME;

    fn settings(&self) -> String {
        "Separate sparse strokes".into()
    }

    fn run(&self, lines: &InfillPaths) -> Result<Self::Output> {
        Ok(ConnectedInfill {
            width_um: lines.width_um,
            chains: lines.segments.iter().map(|s| s.to_vec()).collect(),
            turns: 0,
        })
    }

    fn bytes(out: &ConnectedInfill) -> usize {
        ConnectInfill::bytes(out)
    }
}

fn clears_walls(walls: &WallPaths, edge: Segment, line: crate::bead::Line, allowance: i64) -> bool {
    walls.loops.iter().all(|w| {
        let combined = (w.width_um + line.width_um + 1) / 2;
        let spacing = combined - (line.width_um - line.pitch_um);
        // Allow the configured simplification deviation and the
        // independent rounding of the wall and the two insets.
        let gap = (spacing - allowance - 2).max((w.width_um.max(line.width_um) + 1) / 2);
        crate::geometry::edges(&w.points).all(|wall| !crate::geometry::closer_than(edge, wall, gap))
    })
}

impl ConnectInfill {
    pub(crate) fn limit(&self) -> Option<f64> {
        match self.settings {
            // Retain our three-pitch limit. In v02.09.02.62, make_fills
            // computes the cap before assigning the new filler's spacing.
            InfillConnections::Studio if self.grid.density.percent() > 80. => {
                Some(3. * self.grid.line.pitch_um as f64)
            }
            cap => cap.limit_um().map(f64::from),
        }
    }

    fn walk(&self) -> Walk {
        let step = if self.grid.density == Density::FULL {
            (self.grid.step_nm * 6 + 2) / 5
        } else {
            self.grid.step_nm
        };
        Walk {
            max_step: (step + 999) / 1000,
            limit_um: self.limit().map(|v| v as u32),
            inset: self.inset().core,
            line: self.grid.line,
        }
    }

    fn inset(&self) -> Inset {
        // FillRectilinear.cpp, ExPolygonWithOffset. Convert both absolute
        // distances to scaled coordinates before subtracting them. Wall
        // overlap has already been included in the input boundary.
        let pitch = self.grid.line.pitch_um;
        if let Some(correction) = self.correction {
            let scaled = correction.scaled(pitch);
            Inset {
                outer: scaled / 20,
                core: scaled / 2,
            }
        } else {
            // The object-grid overlap stage uses integer pitch offsets.
            let outer = (pitch + 10) / 20;
            let turn = (9 * pitch + 10) / 20;
            Inset {
                outer: outer * FinePolygons::UNITS_PER_UM,
                core: (outer + turn) * FinePolygons::UNITS_PER_UM,
            }
        }
    }
}

impl Stage for ConnectInfill {
    type Input = (Artifact<InfillPaths>, Option<Bounds>);
    type Output = ConnectedInfill;
    const NAME: &'static str = "Connect infill";
    const VERSION: u32 = 5;

    fn settings(&self) -> String {
        let cap = self
            .limit()
            .map_or_else(|| "uncapped".into(), |v| format!("≤ {:.3} mm", v / 1000.));
        format!("Contour turns {cap} · {}", self.inset().settings())
    }

    fn run(&self, (lines, bounds): &Self::Input) -> Result<Self::Output> {
        let Some(bounds) = bounds else {
            return SeparateStrokes.run(lines);
        };
        sweep::walk_sparse(
            &self.walk(),
            lines,
            &bounds.0,
            Some((&bounds.1, self.overlap_um + i64::from(self.deviation_um))),
            None,
        )
    }

    fn bytes(out: &ConnectedInfill) -> usize {
        size_of::<ConnectedInfill>()
            + out.chains.capacity() * size_of::<Vec<Point>>()
            + out
                .chains
                .iter()
                .map(|p| p.capacity() * size_of::<Point>())
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Density, Ring, Wall, bead::Line};

    pub(super) fn stage(density: u8) -> ConnectInfill {
        ConnectInfill {
            settings: InfillConnections::Studio,
            grid: Rectilinear::new(
                Density::new(density).unwrap(),
                Line {
                    width_um: 400,
                    pitch_um: 400,
                },
                400.,
            ),
            correction: Default::default(),
            overlap_um: 0,
            deviation_um: 0,
        }
    }

    fn rect(lo: Point, hi: Point) -> Ring {
        vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
    }

    #[test]
    fn promoting_an_island_keeps_the_other_islands_native_edge_and_holes() {
        let pocket = rect([0, 0], [1000, 6000]);
        let island = rect([3000, 0], [10_000, 6000]);
        let hole = vec![[5500, 1000], [5500, 5000], [7500, 5000], [7500, 1000]];
        let domain = FinePolygons::new(&[rect([0, 0], [10_000, 6000]), hole.clone()])
            .project(|[x, y]| [x + 31, y])
            .grid();
        let stencil = FineRegions::from_regions(&[rect([1000, -1000], [3000, 7000])]);
        let chosen = vec![island.clone(), hole.clone()];
        let (kept, promoted) = domain
            .polygons()
            .difference(&stencil.polygons())
            .unwrap()
            .grid()
            .partition_components(&chosen)
            .unwrap()
            .unwrap();
        assert_eq!(kept.polygons().into_regions().unwrap(), chosen);
        assert_eq!(promoted.polygons().into_regions().unwrap(), [pocket]);
        let cut = Artifact::new(crate::shell::ShellCut {
            domain: Artifact::new(domain),
            stencil,
        });
        let select = |mask| {
            stage(15)
                .inset()
                .run(&Boundary::Shell {
                    cut: cut.clone(),
                    solid_first: true,
                    after_promotion: Some(Artifact::new(mask)),
                })
                .unwrap()
        };
        let selected = select(chosen);
        assert_eq!(selected.solid_first, Some(true));
        assert_eq!(selected.rings(), (2, 2));
        let x = selected
            .outer
            .working_rings()
            .iter()
            .flatten()
            .map(|p| p[0]);
        assert_eq!(x.clone().min(), Some(302_010));
        assert_eq!(x.max(), Some(998_031));
        // A later operation filled the hole or partially clipped the
        // island. Neither result is evidence of a complete promotion.
        assert!(!select(vec![island]).classic_boundary);
        assert!(!select(vec![rect([3100, 0], [10_000, 6000]), hole]).classic_boundary);
    }

    #[test]
    fn solid_priority_clips_only_the_assigned_shell_and_only_on_its_own_mask() {
        let material = rect([0, 0], [10_000, 6000]);
        let domain = Artifact::new(FineRegions::from_regions(&[material]));
        let stencil = FineRegions::from_regions(&[rect([5000, -1000], [11_000, 7000])]);
        let cut = Artifact::new(crate::shell::ShellCut { domain, stencil });
        let mask = Artifact::new(vec![rect([0, 0], [5000, 6000])]);
        for (first, limit) in [(true, 497_990), (false, 498_000)] {
            let source = Outline {
                mask: mask.clone(),
                boundary: Boundary::Shell {
                    cut: cut.clone(),
                    solid_first: first,
                    after_promotion: None,
                },
            };
            let contours = stage(15).inset().run(&source.for_mask(&mask)).unwrap();
            assert_eq!(contours.solid_first, Some(first));
            let x = contours.outer.working_rings()[0].iter().map(|p| p[0]);
            assert_eq!(x.clone().min(), Some(2000));
            assert_eq!(x.max(), Some(limit));
            let later = Artifact::new(vec![rect([0, 0], [4900, 6000])]);
            let changed = stage(15).inset().run(&source.for_mask(&later)).unwrap();
            assert!(!changed.classic_boundary);
            assert_eq!(changed.solid_first, None);
            assert_eq!(
                changed.free_end_edges().flatten().map(|p| p[0]).max(),
                Some(4880)
            );
        }
    }

    fn rows(area: Regions, walls: Vec<Wall>) -> ConnectedInfill {
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: 400,
            segments: vec![[[0, 1000], [6000, 1000]], [[0, 3000], [6000, 3000]]],
        };
        sweep::connect(&stage(20), &clips, &area, &WallPaths { loops: walls }).unwrap()
    }

    #[test]
    fn a_submicron_core_cannot_enable_a_long_terminal_stroke() {
        use crate::geometry;

        let area = vec![vec![
            [0, 0],
            [13200, 0],
            [13200, 300],
            [6604, 300],
            [6789, 4000],
            [6589, 8000],
            [0, 8000],
        ]];
        let native = geometry::FinePolygons::new(&area)
            .project(|[x, y]| {
                [
                    if (650000..680000).contains(&x) {
                        x - 40
                    } else {
                        x
                    },
                    y,
                ]
            })
            .grid();
        assert_eq!(native.polygons().into_regions().unwrap(), area);
        let nominal = Line {
            width_um: 420,
            pitch_um: 377,
        };
        let (line, step_nm) = nominal.fit(13200);
        let clips = InfillPaths {
            runs: vec![],
            width_um: line.width_um,
            segments: geometry::lines(&area, true, line, geometry::Pattern::Fitted { step_nm })
                .unwrap(),
        };
        let crosses = |boundary| {
            let paths = fitted_turns(
                &clips,
                boundary,
                &WallPaths { loops: vec![] },
                nominal,
                line,
                Default::default(),
            )
            .unwrap();
            assert!(!paths.chains.is_empty());
            paths.segments().any(|[a, b]| a[0] == 6600 && b[0] == 6600)
        };
        // The narrow tip of the core reaches x = 6600.23 µm only
        // after rounding. Studio's native tip stops at 6599.83 µm.
        assert!(crosses(RowBoundary::Fitted(&area)));
        assert!(!crosses(RowBoundary::Native(&native)));
    }

    #[test]
    fn fitted_rows_test_the_half_micron_before_projecting_the_turn() {
        let line = Line {
            width_um: 420,
            pitch_um: 377,
        };
        let area = vec![rect([0, 0], [1000, 4000])];
        let walks = |x| {
            let clips = InfillPaths {
                runs: vec![],
                width_um: line.width_um,
                segments: vec![[[434, 0], [434, 4000]], [[x, 0], [x, 4000]]],
            };
            fitted_turns(
                &clips,
                RowBoundary::Fitted(&area),
                &WallPaths { loops: vec![] },
                line,
                line,
                crate::solid::TurnClearance::default(),
            )
            .unwrap()
        };
        // The contour at x = 811.5 µm lies between the two possible rows.
        let inside = walks(811);
        assert_eq!(inside.turns, 1);
        assert!(inside.segments().any(|[a, b]| a[0] == 811 && b[0] == 811));
        let outside = walks(812);
        assert_eq!(outside.turns, 0);
        assert!(outside.segments().all(|[a, b]| a[0] == 434 && b[0] == 434));
    }

    #[test]
    fn dense_link_limit_is_only_active_above_eighty_percent() {
        assert_eq!(stage(80).limit(), None);
        assert_eq!(stage(81).limit(), Some(1200.));
        assert_eq!(stage(100).limit(), Some(1200.));
    }

    #[test]
    fn disjoint_islands_and_necks_lost_on_inset_never_join() {
        for area in [
            vec![rect([0, 0], [6000, 1900]), rect([0, 2100], [6000, 4000])],
            vec![vec![
                [0, 0],
                [6000, 0],
                [6000, 1500],
                [3150, 1500],
                [3150, 2500],
                [6000, 2500],
                [6000, 4000],
                [0, 4000],
                [0, 2500],
                [2850, 2500],
                [2850, 1500],
                [0, 1500],
            ]],
        ] {
            let paths = rows(area, vec![]);
            assert_eq!(paths.turns, 0);
            assert_eq!(paths.chains.len(), 2);
        }
    }

    #[test]
    fn keeps_an_acute_sparse_return_between_the_two_miter_limits() {
        // The narrow end of this pocket has a miter ratio of sqrt(5).
        // A limit of two would bevel it into a pair of different guides.
        let area = vec![vec![
            [0, 2000],
            [4000, 0],
            [6000, 0],
            [6000, 4000],
            [4000, 4000],
        ]];
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: 400,
            segments: vec![[[2000, 1000], [6000, 1000]], [[2000, 3000], [6000, 3000]]],
        };
        let paths =
            sweep::connect(&stage(20), &clips, &area, &WallPaths { loops: vec![] }).unwrap();
        assert_eq!(paths.turns, 1);
        assert!(paths.chains[0].contains(&[447, 2000]));
    }

    #[test]
    fn follows_the_recess_even_on_a_steep_return() {
        let area = vec![vec![
            [0, 0],
            [6000, 0],
            [6000, 4000],
            [0, 4000],
            [0, 2300],
            [800, 2000],
            [0, 1700],
        ]];
        let paths = rows(area.clone(), vec![]);
        assert_eq!(paths.turns, 1);
        assert!(paths.chains[0].iter().any(|&[x, _]| x > 800 && x < 2000));
        for segment in paths.segments() {
            assert!(crate::geometry::covers(&area, segment).unwrap());
        }
    }

    #[test]
    fn check_the_middle_of_the_turn_against_actual_simplified_walls() {
        let area = vec![rect([0, 0], [6000, 4000])];
        let open = rows(area.clone(), vec![]);
        assert_eq!(
            open.chains,
            [vec![[5980, 1000], [200, 1000], [200, 3000], [5980, 3000]]]
        );
        let wall = Wall {
            depth: 1,
            width_um: 400,
            points: rect([-300, 1800], [-100, 2200]),
        };
        let blocked = rows(area, vec![wall]);
        assert_eq!(blocked.turns, 0);
        assert_eq!(blocked.chains.len(), 2);
    }

    #[test]
    fn grazing_rows_are_consumed_without_a_deposit() {
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: 400,
            segments: vec![[[0, 100], [6000, 100]], [[0, 2100], [6000, 2100]]],
        };
        let area = vec![rect([0, 0], [6000, 4000])];
        let paths =
            sweep::connect(&stage(20), &clips, &area, &WallPaths { loops: vec![] }).unwrap();
        assert_eq!(paths.turns, 0);
        assert_eq!(paths.chains, [vec![[5980, 2100], [20, 2100]]]);
    }
}
