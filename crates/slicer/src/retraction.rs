// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::detect_surfaces_type,
//! GCode::needs_retraction and GCode/RetractWhenCrossingPerimeters.cpp
//! (Bambu Lab, Prusa Research and contributors). Prove each directed fill
//! gap in object space. Match it to a placed transfer before wiping.
use crate::{
    Branch, LayerPort, LocalOrder, Planning, Point, Regions, RetractionPlan, RetractionSettings,
    Segment, TransferPlan, Travel, WallPaths,
    geometry::{self, cross, edges},
    planning::LayerPaths,
    stages::Normalize,
};
use pipeline::{Artifact, Boundary, Port, Result, Stage, Window};

impl Planning {
    pub fn check_infill_links(&self) -> bool {
        self.reduce_infill_retraction
            && self.travel == Travel::Direct
            && self.machine.retraction.distance_um > 0
    }

    /// Studio uses the nominal inner width at every perimeter, even on
    /// a layer with only an outer perimeter. Fall back to the nozzle.
    pub fn wall_proximity_um(&self) -> u32 {
        if self.widths.inner_unset {
            self.bridges.nozzle_um
        } else {
            self.widths.inner_um
        }
    }

    /// Whether the printer looks at the first layer before it starts the second.
    pub(crate) fn scans_first_layer(&self) -> bool {
        self.profile.controller.is_some() && self.job.firmware.scan_first_layer
    }
}

pub(crate) fn build(
    b: &mut Branch,
    order: &LayerPort<LocalOrder>,
    paths: &LayerPort<LayerPaths>,
    walls: &LayerPort<WallPaths>,
    p: Planning,
    reads: &mut crate::reads::Reads,
) {
    use crate::OptionKey::*;
    let strength = b.strength;
    let below = i32::from(strength.bottom_layers > 0);
    let above = i32::from(strength.top_layers > 0);
    let outer = p.widths.outer_um;
    let regions = b
        .regions
        .window(-below..=above, Boundary::Empty)
        .unwrap()
        .map_first(
            Internal(p.widths.first_um.unwrap_or(outer)),
            Internal(outer),
        );
    reads.bind(&regions.node, [TopLayers, BottomLayers, OuterWidth]);
    if p.widths.first_um.is_some() {
        reads.first(&regions.node, [TopLayers, BottomLayers, FirstWidth]);
    }
    let gaps = order
        .zip(paths)
        .derive("Fill gaps", |(order, paths)| paths.fill_gaps(order));
    let bounds = regions.zip(walls);
    let crossings = gaps.zip(&bounds).map(CheckCrossings {
        enabled: strength.density > crate::Density::NONE,
    });
    reads.bind(&crossings.node, [Infill]);
    let minimum = p.machine.retraction.min_travel_um;
    let links = crossings
        .zip(&bounds)
        .derive("Clear fill gaps", |(checked, bounds)| {
            (
                checked.clear.clone(),
                (!checked.clear.is_empty()).then(|| bounds.clone()),
            )
        })
        .map(CheckLinks {
            minimum,
            proximity: p.wall_proximity_um(),
        });
    reads.bind(&links.node, [InnerWidth, MinTravel]);
    b.internal_regions = Some(regions);
    b.infill_crossings = Some(crossings);
    b.infill_links = Some(links);
}

// Unlike the fill partition, these surfaces use the immediate neighbours
// only. A buried skin, bridge landing or shell can be internal even when
// the layer contains no sparse strokes.
#[derive(Hash)]
struct Internal(u32);

impl Stage for Internal {
    type Input = Window<Regions>;
    type Output = Regions;
    const NAME: &'static str = "Internal regions";
    fn settings(&self) -> String {
        format!(
            "Adjacent faces · {:.3} mm opening",
            f64::from(self.0) / 10_000.
        )
    }
    fn run(&self, layers: &Window<Regions>) -> Result<Regions> {
        let here = layers.at(0).expect("current layer");
        let mut internal = (**here).clone();
        for offset in layers.offsets().filter(|&i| i != 0) {
            let Some(other) = layers.at(offset) else {
                return Ok(vec![]);
            };
            if other.is_empty() || internal.is_empty() {
                return Ok(vec![]);
            }
            if here.fingerprint() == other.fingerprint() {
                continue;
            }
            // Studio expands the clip by 0.1 µm before taking the
            // difference. This is below the resolution of our grid.
            let exposed = geometry::difference(here, other)?;
            if !exposed.is_empty() {
                let radius = f64::from(self.0) / 10.;
                let inset = |r: &Regions, d| geometry::Insets::with_miter_limit(r, 3.).at_um(d);
                let face = inset(&inset(&exposed, radius)?, -radius)?;
                internal = geometry::difference(&internal, &face)?;
            }
        }
        Ok(internal)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

#[derive(Default, Hash)]
pub struct InfillCrossings {
    pub candidates: usize,
    pub outside: usize,
    pub crossed: usize,
    /// Original directed endpoints. Projected separately from diagnostics
    /// so changing a rejected gap need not repeat proximity checks.
    pub clear: Artifact<Vec<Segment>>,
}

type Bounds = (Artifact<Regions>, Artifact<WallPaths>);

fn boundaries((regions, walls): &Bounds) -> impl Iterator<Item = Segment> + '_ {
    regions
        .iter()
        .flat_map(|r| edges(r))
        .chain(walls.loops.iter().flat_map(|w| edges(&w.points)))
}

// Both closed intervals overlap on both axes and neither lies strictly
// on one side of the other's supporting line. Include vertex grazes,
// coincident edges and endpoint contact, including at a seam opening.
fn touches([a, b]: Segment, [c, d]: Segment) -> bool {
    (0..2).all(|i| a[i].max(b[i]) >= c[i].min(d[i]) && c[i].max(d[i]) >= a[i].min(b[i]))
        && cross(a, b, c).signum() * cross(a, b, d).signum() <= 0
        && cross(c, d, a).signum() * cross(c, d, b).signum() <= 0
}

#[derive(Hash)]
struct CheckCrossings {
    enabled: bool,
}
impl Stage for CheckCrossings {
    type Input = (Artifact<Vec<Segment>>, Artifact<Bounds>);
    type Output = InfillCrossings;
    const NAME: &'static str = "Infill crossings";
    fn settings(&self) -> String {
        if self.enabled {
            "One internal island · no boundary or perimeter contact"
        } else {
            "Disabled at zero infill density"
        }
        .into()
    }
    fn run(&self, (gaps, bounds): &Self::Input) -> Result<InfillCrossings> {
        let mut result = InfillCrossings::default();
        if !self.enabled {
            return Ok(result);
        }
        let mut clear = vec![];
        result.candidates = gaps.len();
        for &s in gaps.iter() {
            // With no boundary contact a single point proves membership
            // of the entire segment in one component, including holes.
            if bounds
                .0
                .iter()
                .filter(|r| geometry::contains(r, s[0]))
                .count()
                % 2
                == 0
            {
                result.outside += 1;
            } else if boundaries(bounds).any(|e| touches(s, e)) {
                result.crossed += 1;
            } else {
                clear.push(s);
            }
        }
        result.clear = Artifact::new(clear);
        Ok(result)
    }
    fn bytes(out: &InfillCrossings) -> usize {
        out.clear.capacity() * size_of::<Segment>()
    }
}

#[derive(Default, Hash)]
pub struct InfillLinks {
    pub short: usize,
    pub near_wall: usize,
    /// Sorted, directed local gaps that reach the retraction threshold.
    pub eligible: Vec<Segment>,
}

#[derive(Hash)]
struct CheckLinks {
    minimum: u32,
    proximity: u32,
}
impl CheckLinks {
    // Studio samples at half the minimum retraction travel near a wall.
    // Farther away, the nearest boundary distance bounds the next step.
    // Accumulate only intervals whose two samples are both close.
    fn near_wall(&self, [a, b]: Segment, length: f64, bounds: &Bounds) -> bool {
        let limit = f64::from(self.minimum);
        let radius = f64::from(self.proximity);
        if limit == 0. || radius == 0. || length <= limit {
            return false;
        }
        let step = limit * 0.5;
        let delta = geometry::sub(b.map(|n| n as f64), a.map(|n| n as f64));
        let mut at = 0.;
        let mut previous_near = false;
        let mut consecutive = 0.;
        while at <= length {
            let sample = geometry::along(a.map(|n| n as f64), delta, at / length);
            let d = boundaries(bounds)
                .map(|[u, v]| geometry::distance2(sample, u.map(|n| n as f64), v.map(|n| n as f64)))
                .fold(f64::INFINITY, f64::min)
                .sqrt();
            let near = d <= radius;
            // Each interval starting near a boundary advances by exactly step.
            consecutive = if near && previous_near {
                consecutive + step
            } else {
                0.
            };
            if consecutive >= limit {
                return true;
            }
            previous_near = near;
            at += step.max(d - radius);
        }
        false
    }
}
impl Stage for CheckLinks {
    type Input = (Artifact<Vec<Segment>>, Option<Artifact<Bounds>>);
    type Output = InfillLinks;
    const NAME: &'static str = "Infill links";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "Keep retraction within {:.3} mm of a boundary for {:.3} mm",
            f64::from(self.proximity) / 1000.,
            f64::from(self.minimum) / 1000.
        )
    }
    fn run(&self, (clear, bounds): &Self::Input) -> Result<InfillLinks> {
        let mut result = InfillLinks::default();
        let Some(bounds) = bounds else {
            return Ok(result);
        };
        for &s @ [a, b] in clear.iter() {
            let length = ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64);
            if length < f64::from(self.minimum) {
                result.short += 1;
            } else if self.near_wall(s, length, bounds) {
                result.near_wall += 1;
            } else {
                result.eligible.push(s);
            }
        }
        result.eligible.sort_unstable();
        Ok(result)
    }
    fn bytes(out: &InfillLinks) -> usize {
        out.eligible.capacity() * size_of::<Segment>()
    }
}

pub(crate) fn link(
    branches: &[Branch],
    placements: &Port<Vec<crate::Placement>>,
    transfers: &Port<TransferPlan>,
    settings: RetractionSettings,
) -> Port<RetractionPlan> {
    let local = Port::gather(
        branches
            .iter()
            .map(|b| b.infill_links.as_ref().unwrap().all())
            .collect(),
    );
    transfers
        .zip(&placements.zip(&local))
        .then(Reduce { settings })
}

#[derive(Hash)]
struct Reduce {
    settings: RetractionSettings,
}
impl Stage for Reduce {
    type Input = (
        Artifact<TransferPlan>,
        Artifact<crate::PlacedLayers<InfillLinks>>,
    );
    type Output = RetractionPlan;
    const NAME: &'static str = "Retraction";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("{} · reduce within internal fill", self.settings.settings())
    }
    fn run(&self, (plan, layers): &Self::Input) -> Result<Self::Output> {
        let lookup = crate::placed_layers(layers)?;
        self.settings.plan(plan, |t| eligible(&t.gap, &lookup))
    }
    fn bytes(out: &Self::Output) -> usize {
        RetractionSettings::bytes(out)
    }
}

pub(crate) fn eligible(
    gap: &crate::Gap,
    lookup: &std::collections::BTreeMap<mesh::ObjectId, (Point, &crate::LayerStack<InfillLinks>)>,
) -> Result<bool> {
    let Some((id, layer)) = gap.fill_pair else {
        return Ok(false);
    };
    if lookup.is_empty() {
        return Ok(false);
    }
    let &([x, y], stack) = lookup.get(&id).ok_or("Missing infill geometry")?;
    let links = stack.at(layer).ok_or("Missing infill layer")?;
    let segment = [gap.from, gap.to].map(|[a, b, _]| [a - x, b - y]);
    Ok(links.eligible.binary_search(&segment).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ring, Wall};

    fn rect(x: i64, y: i64, right: i64, top: i64) -> Ring {
        vec![[x, y], [right, y], [right, top], [x, top]]
    }

    fn bounds(regions: Regions, walls: Vec<Ring>) -> Artifact<Bounds> {
        let loops = walls
            .into_iter()
            .map(|points| Wall {
                points,
                width_um: 450,
                depth: 1,
            })
            .collect();
        Artifact::new((Artifact::new(regions), Artifact::new(WallPaths { loops })))
    }

    #[test]
    fn one_internal_island_no_wall_or_boundary_contact_in_either_direction() {
        let mut hole = rect(1000, 2000, 2000, 4000);
        hole.reverse();
        let bounds = bounds(
            vec![rect(0, 0, 8000, 8000), hole, rect(9000, 0, 10000, 8000)],
            vec![rect(4000, 4500, 5000, 5500)],
        );
        let good = [[500, 1000], [7500, 1000]];
        let mut gaps = vec![good];
        for s in [
            [[0, 0], [0, 8000]],          // collinear
            [[100, 1000], [8001, 1000]],  // leaves by 1 µm
            [[500, 3000], [7000, 3000]],  // hole away from midpoint
            [[1500, 3000], [1600, 3500]], // wholly in void
            [[500, 5000], [9500, 5000]],  // detached island
            [[500, 2500], [2000, 1000]],  // touches one hole vertex
            [[3000, 5000], [7000, 5000]], // crosses a perimeter
            [[3000, 5000], [4000, 5000]], // stops on its closing edge
        ] {
            gaps.extend([s, [s[1], s[0]]]);
        }
        let input = (Artifact::new(gaps), bounds);
        let checked = CheckCrossings { enabled: true }.run(&input).unwrap();
        assert_eq!(&**checked.clear, &[good]);
        assert_eq!(checked.outside + checked.crossed + 1, checked.candidates);
        assert!(
            CheckCrossings { enabled: false }
                .run(&input)
                .unwrap()
                .clear
                .is_empty()
        );
    }

    #[test]
    fn a_brief_approach_is_allowed_but_sustained_proximity_keeps_retraction() {
        let area = bounds(
            vec![rect(0, 0, 20000, 10000)],
            vec![rect(7000, 4000, 12000, 6000)],
        );
        let checks = CheckLinks {
            minimum: 1000,
            proximity: 450,
        };
        let long = [[1000, 3000], [19000, 3000]];
        let separate = [[100, 2000], [19900, 2000]];
        let equal = [[500, 100], [1500, 100]];
        let gaps = vec![
            long,
            separate,
            equal,
            [[1000, 450], [11000, 450]],   // on the proximity limit
            [[1000, 2500], [1999, 2500]],  // too short
            [[3000, 3700], [18000, 3700]], // both ends far from the inner wall
        ];
        let checked = checks
            .run(&(Artifact::new(gaps), Some(area.clone())))
            .unwrap();
        assert_eq!(checked.short, 1);
        assert_eq!(checked.near_wall, 2);
        assert_eq!(checked.eligible, [separate, equal, long]);
        let along_wall = [[500, 100], [3500, 100]];
        for (minimum, proximity) in [(0, 450), (1000, 0)] {
            assert!(!CheckLinks { minimum, proximity }.near_wall(along_wall, 3000., &area));
        }
    }
}
