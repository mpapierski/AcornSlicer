// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PerimeterGenerator::process_classic,
//! Geometry/MedialAxis.cpp, ExPolygon.cpp and VariableWidth.cpp (Bambu Lab,
//! Prusa Research and contributors). Distances are on our micrometre grid.
mod axis;
mod paths;
use crate::{
    Perimeters, Regions, Wall, WallPaths,
    bead::Line,
    geometry,
    stages::{Classic, Normalize},
};
pub(crate) use paths::StartLoops;
pub use paths::{GapPath, GapPaths};
use pipeline::{Artifact, LayerPort, Result, Stage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClassicSettings {
    /// Optional single tracks where even the outer loop cannot fit.
    pub detect_thin_wall: bool,
    /// Minimum gap path length after extending and pruning the skeleton.
    pub filter_out_gap_fill_um: u32,
}

#[derive(Hash, Clone, Copy)]
pub(crate) struct OffsetSettings {
    pub thin_nozzle_um: Option<u32>,
    pub resolution: u32,
    pub min_width_um: i64,
}

#[derive(Hash, Default)]
pub(crate) struct Residual {
    between: Regions,
    thin: Regions,
}
impl Residual {
    pub fn bytes(&self) -> usize {
        Normalize::bytes(&self.between) + Normalize::bytes(&self.thin)
    }
}

// Studio uses 20% of the process resolution for Classic surfaces
// when fitting arcs. Unlike seam-bearing wall paths, polygon boundaries
// may discard sub-resolution reversals introduced by repeated offsets.
fn surface(source: &Regions, resolution: u32) -> Result<Regions> {
    if resolution == 0 {
        return Ok(source.clone());
    }
    simplify(source, f64::from(resolution) / 5.)
}
fn simplify(source: &Regions, tolerance: f64) -> Result<Regions> {
    let mut reduced = vec![];
    for ring in source {
        let r = geometry::simplify_open(ring, tolerance);
        if r.len() < 3 || geometry::twice_area(&r).signum() != geometry::twice_area(ring).signum() {
            reduced.push(ring.clone());
        } else {
            reduced.push(r);
        }
    }
    let result = geometry::normalize(&reduced)?;
    if result.len() != source.len() {
        return Ok(source.clone());
    }
    Ok(result)
}

fn inset(region: &Regions, um: f64) -> Result<Regions> {
    geometry::Insets::with_miter_limit(region, 3.).at_um(um)
}

fn collapse(region: &Regions, distance: f64, radius: f64) -> Result<Regions> {
    inset(&inset(region, distance + radius)?, -radius)
}

/// The opening is also required with thin wall detection off. Otherwise
/// two inner tracks can occupy the space intended for a single bead.
fn inner_step(last: &Regions, distance: f64, pitch: i64) -> Result<(Regions, Regions)> {
    let next = collapse(last, distance, 0.3 * pitch as f64)?;
    let left = geometry::difference(
        &inset(last, distance / 2.)?,
        &inset(&next, -distance / 2. - 1.)?,
    )?;
    Ok((next, left))
}

pub(crate) fn perimeters(c: &Classic, s: OffsetSettings, layer: &Regions) -> Result<Perimeters> {
    c.outer.validate()?;
    if c.count > 1 {
        c.inner.validate()?;
    }
    let width = c.outer.width_um as f64;
    let pitch = c.outer.pitch_um as f64;
    let mut residual = Residual::default();
    let mut loops = vec![];
    let mut last = vec![];
    // Small-loop eligibility is per island. A large neighbour must not
    // prevent a detached sliver from receiving a reduced outer width.
    for island in geometry::components(&surface(layer, s.resolution)?) {
        let (outer, width_um) = if let Some(nozzle) = s.thin_nozzle_um {
            if nozzle == 0 {
                return Err("Thin walls require a positive nozzle diameter".into());
            }
            let outer = collapse(&island, width / 2., 0.3 * pitch)?;
            let remainder = geometry::difference(&island, &inset(&outer, -width / 2. - 1.)?)?;
            residual
                .thin
                .extend(collapse(&remainder, 0., f64::from(nozzle) / 6.)?);
            (outer, c.outer.width_um)
        } else {
            let area = island.iter().map(|r| geometry::twice_area(r)).sum::<i128>() as f64 / 2.;
            let narrow = area < (width + 0.78 * pitch) * 10_000.
                && inset(&island, width / 2. + 0.39 * pitch)?.is_empty();
            let w = if narrow {
                (width - 0.11 * pitch).round() as i64
            } else {
                c.outer.width_um
            };
            let w = w.max(s.min_width_um);
            let outer = inset(&island, w as f64 / 2.)?;
            if narrow {
                loops.extend(outer.into_iter().map(|points| Wall {
                    depth: 0,
                    width_um: w,
                    points,
                }));
                continue;
            }
            (outer, w)
        };
        last.extend(outer.iter().cloned());
        loops.extend(outer.into_iter().map(|points| Wall {
            depth: 0,
            width_um,
            points,
        }));
    }
    for depth in 1..c.count {
        if last.is_empty() {
            break;
        }
        let prev = if depth == 1 { c.outer } else { c.inner };
        let distance = (prev.pitch_um + c.inner.pitch_um) as f64 / 2.;
        let (next, gaps) = inner_step(&last, distance, c.inner.pitch_um)?;
        residual.between.extend(gaps);
        loops.extend(next.iter().cloned().map(|points| Wall {
            depth,
            width_um: c.inner.width_um,
            points,
        }));
        last = next;
    }
    Ok(Perimeters {
        walls: Artifact::new(WallPaths { loops }),
        interior: Artifact::new(last),
        residual: Artifact::new(residual),
    })
}

pub struct GapBranch {
    pub areas: LayerPort<GapAreas>,
    pub axes: LayerPort<GapPaths>,
    pub paths: LayerPort<GapPaths>,
    pub coverage: LayerPort<Regions>,
}

impl GapBranch {
    pub(crate) fn build(
        perimeters: &LayerPort<Perimeters>,
        settings: ClassicSettings,
        planning: &crate::Planning,
        density: crate::Density,
        lines: impl Fn(bool) -> (Line, Line, i64),
    ) -> (Self, LayerPort<Regions>) {
        let last = perimeters.select("Last wall centres", |p| &p.interior);
        let residual = perimeters.select("Wall residuals", |p| &p.residual);
        let resolution = planning.wall_resolution.max_deviation_um;
        // Only the two zero crossings affect geometry. The actual density
        // belongs to sparse fill and the positive rate belongs to Speed.
        let enabled = planning.machine.speed.gap_mm_s > 0;
        let stages = |first| {
            let (outer, inner, last_pitch) = lines(first);
            let find = FindGaps {
                enabled,
                trial: enabled && density.percent() > 0,
                inner,
                last_pitch,
                resolution,
            };
            let thin = settings
                .detect_thin_wall
                .then_some((planning.bridges.nozzle_um, outer));
            (
                find,
                Trace { inner, thin },
                Interior(last_pitch, resolution),
            )
        };
        let (first, first_axis, first_inset) = stages(true);
        let (rest, axis, inset) = stages(false);
        let areas = last.zip(&residual).map_first(first, rest);
        let axes = areas.map_first(first_axis, axis);
        let paths = axes.map(Filter(settings.filter_out_gap_fill_um));
        let coverage = paths.map(Coverage);
        let interior = last.zip(&coverage).map_first(first_inset, inset);
        (
            Self {
                areas,
                axes,
                paths,
                coverage,
            },
            interior,
        )
    }
}

#[derive(Hash)]
pub struct GapAreas {
    pub gaps: Regions,
    pub thin: Regions,
}

#[derive(Hash)]
struct FindGaps {
    enabled: bool,
    trial: bool,
    inner: Line,
    last_pitch: i64,
    resolution: u32,
}

impl Stage for FindGaps {
    type Input = (Artifact<Regions>, Artifact<Residual>);
    type Output = GapAreas;
    const NAME: &'static str = "Perimeter gaps";
    fn settings(&self) -> String {
        if !self.enabled {
            return "Gap fill off · retain detected thin walls".into();
        }
        format!(
            "{} · {:.0}–{} µm · simplify {:.1} µm",
            if self.trial {
                "Between and after walls"
            } else {
                "Between walls only"
            },
            self.inner.width_um as f64 * 0.12,
            self.inner.pitch_um * 2,
            self.resolution as f64 / 5.
        )
    }
    fn run(&self, (last, residual): &Self::Input) -> Result<GapAreas> {
        let mut gaps = vec![];
        if self.enabled || !residual.thin.is_empty() {
            self.inner.validate()?;
        }
        if self.enabled {
            gaps.clone_from(&residual.between);
            if self.trial && !last.is_empty() {
                let d = (self.last_pitch + self.inner.pitch_um) as f64 / 2.;
                gaps.extend(inner_step(last, d, self.inner.pitch_um)?.1);
            }
            if !gaps.is_empty() {
                let all = geometry::normalize(&gaps)?;
                let low = collapse(&all, 0., self.inner.width_um as f64 * 0.06)?;
                let high = collapse(&all, 0., self.inner.pitch_um as f64)?;
                gaps = geometry::difference(&low, &high)?;
                gaps = surface(&gaps, self.resolution)?;
            }
        }
        Ok(GapAreas {
            gaps,
            thin: residual.thin.clone(),
        })
    }
    fn bytes(out: &GapAreas) -> usize {
        Normalize::bytes(&out.gaps) + Normalize::bytes(&out.thin)
    }
}

#[derive(Hash)]
struct Trace {
    inner: Line,
    thin: Option<(u32, Line)>,
}
impl Stage for Trace {
    type Input = GapAreas;
    type Output = GapPaths;
    const NAME: &'static str = "Variable width paths";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let mut label = format!("Segment Voronoi · {} · 50 µm width tolerance", self.inner);
        if let Some((nozzle, _)) = self.thin {
            label.push_str(&format!(" · thin walls from {:.0} µm", nozzle as f64 / 3.));
        }
        label
    }
    fn run(&self, areas: &GapAreas) -> Result<GapPaths> {
        let mut out = GapPaths::default();
        let mut add = |regions: &Regions, low, high, thin| -> Result<()> {
            for component in geometry::components(regions) {
                for chain in axis::trace(&component, low, high)? {
                    let extra = self.inner.width_um - self.inner.pitch_um;
                    if let Some(path) = paths::extrusion(chain, extra, thin) {
                        out.paths.push(path);
                    }
                }
            }
            Ok(())
        };
        if let Some((nozzle, outer)) = self.thin {
            let high = outer.width_um as f64 + (outer.pitch_um + self.inner.pitch_um) as f64 / 2.;
            add(&areas.thin, nozzle as f64 / 3., high, true)?;
        }
        add(
            &areas.gaps,
            self.inner.width_um as f64 * 0.12,
            self.inner.pitch_um as f64 * 2.,
            false,
        )?;
        Ok(out)
    }
    fn bytes(out: &GapPaths) -> usize {
        out.bytes()
    }
}

#[derive(Hash)]
struct Filter(u32);
impl Stage for Filter {
    type Input = GapPaths;
    type Output = GapPaths;
    const NAME: &'static str = "Gap length";
    fn settings(&self) -> String {
        format!(
            "Keep gaps at least {:.3} mm · retain thin walls",
            self.0 as f64 / 1000.
        )
    }
    fn run(&self, input: &GapPaths) -> Result<GapPaths> {
        Ok(GapPaths {
            paths: input
                .paths
                .iter()
                .filter(|p| p.thin_wall || p.length_um() >= self.0 as f64)
                .cloned()
                .collect(),
        })
    }
    fn bytes(out: &GapPaths) -> usize {
        out.bytes()
    }
}

#[derive(Hash)]
struct Coverage;
impl Stage for Coverage {
    type Input = GapPaths;
    type Output = Regions;
    const NAME: &'static str = "Gap coverage";
    fn settings(&self) -> String {
        "Footprints of accepted gap beads before seam trimming".into()
    }
    fn run(&self, input: &GapPaths) -> Result<Regions> {
        let mut covered = vec![];
        for path in input.paths.iter().filter(|p| !p.thin_wall) {
            let mut first = 0;
            for run in path.widths_um.chunk_by(|a, b| a == b) {
                let end = first + run.len();
                covered.extend(geometry::stroke_area(
                    &path.points[first..=end].to_vec(),
                    run[0],
                )?);
                first = end;
            }
        }
        geometry::normalize(&covered)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

/// Subtract deposited material before taking the half-pitch inset. A
/// rejected skeleton must not cut a hole in a neighbouring solid surface.
#[derive(Hash)]
struct Interior(i64, u32);
impl Stage for Interior {
    type Input = (Artifact<Regions>, Artifact<Regions>);
    type Output = Regions;
    const NAME: &'static str = "Fill area";
    fn settings(&self) -> String {
        format!("After gap fill · {:.1} µm inset", self.0 as f64 / 2.)
    }
    fn run(&self, (last, covered): &Self::Input) -> Result<Regions> {
        let remainder = geometry::difference(last, covered)?;
        let remainder = if self.1 > 0 {
            simplify(&remainder, f64::from(self.1))?
        } else {
            remainder
        };
        inset(&remainder, self.0 as f64 / 2.)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

/// Remove residual slits that cannot hold solid infill even after overlap.
/// Keep the unexpanded projection available for shells and connection tests.
#[derive(Hash)]
pub(crate) struct Finish(pub crate::bead::Overlap);
impl Stage for Finish {
    type Input = Regions;
    type Output = Regions;
    const NAME: &'static str = "Classic fill area";
    fn settings(&self) -> String {
        format!(
            "{} · collapse below {:.1} µm",
            self.0.settings(),
            self.0.solid_pitch_um as f64 * 0.6
        )
    }
    fn run(&self, input: &Regions) -> Result<Regions> {
        let extension = self.0.extension();
        if extension > (self.0.wall_pitch_um + 1) / 2 {
            return Err("Infill overlap exceeds the innermost wall centre".into());
        }
        collapse(
            input,
            -(extension as f64),
            self.0.solid_pitch_um as f64 * 0.3,
        )
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}
