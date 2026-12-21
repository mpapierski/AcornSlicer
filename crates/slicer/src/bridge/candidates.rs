// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PrintObject.cpp 2887–2934 and
//! LayerRegion.cpp 324–405, 716–871, BridgeDetector.hpp 77–121.
//! See the parent module for attribution.
use super::{BridgeDirection, BridgeSurface, Detection, Surfaces, footprint, surface_bytes};
use crate::{
    FillAreas, Regions, Segment,
    geometry::{self, Insets},
    stages::Normalize,
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Hash, Default)]
pub struct BridgeCandidates {
    pub internal: Vec<Regions>,
    pub external: Artifact<Surfaces>,
    pub landings: Artifact<Regions>,
    pub(super) protected: Regions,
    pub(super) interior: Artifact<Regions>,
}

#[derive(Hash)]
struct Find {
    solid: i64,
    over_sparse: bool,
    shell_um: i64,
    wall_pitch_um: i64,
}

type Neighbours = (Artifact<Window<Regions>>, Artifact<Window<FillAreas>>);
type Current = (Artifact<Regions>, Artifact<FillAreas>);

pub(super) fn build(
    opts: &Detection,
    regions: &LayerPort<Regions>,
    interior: &LayerPort<Regions>,
    partition: &LayerPort<FillAreas>,
) -> LayerPort<BridgeCandidates> {
    let slices = regions.window(-1..=1, Boundary::Empty).unwrap();
    let lower = partition.window(-1..=-1, Boundary::Empty).unwrap();
    interior.zip(partition).zip(&slices.zip(&lower)).map(Find {
        solid: opts.solid.pitch_um,
        over_sparse: opts.over_sparse,
        shell_um: opts.shell_um,
        wall_pitch_um: opts.wall_pitch_um,
    })
}

pub(super) fn dense(fill: &FillAreas) -> Result<Regions> {
    let mut area = (*fill.top).clone();
    area.extend(fill.bottom.iter().cloned());
    geometry::normalize(&area)
}

impl Stage for Find {
    type Input = (Artifact<Current>, Artifact<Neighbours>);
    type Output = BridgeCandidates;
    const NAME: &'static str = "Bridge candidates";
    fn settings(&self) -> String {
        format!(
            "{} µm solid pitch · {} µm shell · {}",
            self.solid,
            self.shell_um,
            if self.over_sparse {
                "air and sparse"
            } else {
                "air only"
            }
        )
    }
    fn run(&self, (current, adjacent): &Self::Input) -> Result<Self::Output> {
        let (interior, fill) = &**current;
        let (slices, lower) = &**adjacent;
        let mut out = BridgeCandidates::default();
        let (Some(below), Some(prev)) = (slices.at(-1), lower.at(-1)) else {
            return Ok(out);
        };
        if fill.top.is_empty() && fill.bottom.is_empty() {
            return Ok(out);
        }
        let solid = dense(fill)?;
        let air = geometry::difference(&solid, below)?;
        if !air.is_empty() {
            out.external =
                Artifact::new(self.air_surfaces(&air, interior, &solid, &fill.sparse)?);
        }
        let p = self.solid;
        if self.over_sparse && !prev.sparse.is_empty() {
            // Remove thin slivers of lower solid before giving supported
            // material a three-pitch margin. Wall bands get the same margin.
            let mut lower = dense(prev)?;
            let support = Insets::new(&lower).at(p)?;
            lower.extend(prev.sparse.iter().cloned());
            let lower = geometry::normalize(&lower)?;
            let unsupported = geometry::difference(
                &Insets::new(&lower).at(3 * p)?,
                &super::grow(&support, 4 * p)?,
            )?;
            let covered = if let Some(above) = slices.at(1) {
                geometry::intersection(&solid, above)?
            } else {
                vec![]
            };
            let inner = geometry::difference(&covered, &footprint(&out.external)?)?;
            for component in geometry::components(&inner) {
                let free = geometry::intersection(&component, &unsupported)?;
                let area = |r: &Regions| r.iter().map(|p| geometry::twice_area(p)).sum::<i128>();
                if free.is_empty()
                    || (area(&free) < area(&component) && area(&free) <= 18 * i128::from(p).pow(2))
                {
                    continue;
                }
                let mut seed = geometry::intersection(&component, &super::grow(&free, 4 * p)?)?;
                // Include small supported remnants which would become
                // isolated slivers of ordinary solid fill.
                for part in geometry::difference(&component, &super::grow(&seed, p)?)? {
                    let a = geometry::twice_area(&part);
                    if a > 2 * i128::from(p).pow(2) && a < 24_000 * i128::from(p) {
                        seed.push(part)
                    }
                }
                out.internal.push(geometry::normalize(&seed)?);
            }
            if !out.internal.is_empty() {
                out.protected = geometry::difference(&solid, &inner)?;
                out.interior = interior.clone();
            }
        }
        if !out.external.is_empty() || !out.internal.is_empty() {
            out.landings = if self.over_sparse && !prev.sparse.is_empty() {
                Artifact::new(geometry::difference(below, &prev.sparse)?)
            } else {
                below.clone()
            };
        }
        Ok(out)
    }
    fn bytes(out: &Self::Output) -> usize {
        size_of::<BridgeCandidates>()
            + surface_bytes(&out.external)
            + Normalize::bytes(&out.protected)
            + Normalize::bytes(&out.landings)
            + out.internal.iter().map(Normalize::bytes).sum::<usize>()
    }
}

fn edges(area: &Regions) -> impl Iterator<Item = Segment> + '_ {
    area.iter().flat_map(|r| geometry::edges(r))
}

// Pick the tangent with the smallest total projection onto its normal.
// Fully surrounded holes use the minor principal axis instead.
fn air_direction(body: &Regions, banks: &Regions) -> Result<BridgeDirection> {
    let floating = geometry::clip_segments(banks, edges(body), false)?;
    if floating.is_empty() {
        let n = body.iter().map(Vec::len).sum::<usize>() as f64;
        let (x, y) = body
            .iter()
            .flatten()
            .fold((0., 0.), |(x, y), p| (x + p[0] as f64, y + p[1] as f64));
        let (mut xx, mut xy, mut yy) = (0., 0., 0.);
        for p in body.iter().flatten() {
            let (a, b) = (p[0] as f64 - x / n, p[1] as f64 - y / n);
            xx += a * a;
            xy += a * b;
            yy += b * b;
        }
        return Ok(BridgeDirection::radians(0.5 * (-2. * xy).atan2(yy - xx)));
    }
    let mut directions = std::collections::BTreeMap::new();
    for [a, b] in &floating {
        let (x, y) = ((b[0] - a[0]) as f64, (b[1] - a[1]) as f64);
        let angle = y.atan2(x);
        directions
            .entry((angle * 1000.).ceil() as i32)
            .or_insert(angle);
    }
    let score = |dir: f64| {
        let (s, c) = dir.sin_cos();
        floating
            .iter()
            .map(|[a, b]| ((b[1] - a[1]) as f64 * c - (b[0] - a[0]) as f64 * s).abs())
            .sum::<f64>()
    };
    Ok(BridgeDirection::radians(
        directions
            .into_values()
            .min_by(|&a, &b| score(a).total_cmp(&score(b)))
            .unwrap(),
    ))
}

// Advance all bridge bodies together inside the eligible bank material.
// Shared anchors between distinct directions go to the first wave to
// reach them. No wave may take another bridge's original body.
impl Find {
    fn air_surfaces(
        &self,
        air: &Regions,
        interior: &Regions,
        solid: &Regions,
        sparse: &Regions,
    ) -> Result<Surfaces> {
        let banks = super::grow(&geometry::difference(interior, air)?, 1)?;
        let mut groups = Vec::new();
        for body in geometry::components(air) {
            let axis = air_direction(&body, &banks)?;
            groups.push((body, axis));
        }
        let reach = (self.shell_um as f64 * std::f64::consts::SQRT_2).round() as i64;
        let mut used = air.clone();
        let steps = ((reach + 99) / 100).clamp(1, 5);
        for i in 1..=steps {
            for (body, _) in &mut groups {
                let mut extra = vec![];
                for (area, distance) in [(solid, reach), (sparse, self.wall_pitch_um)] {
                    if area.is_empty() || distance <= 0 {
                        continue;
                    }
                    let step = i * distance / steps - (i - 1) * distance / steps;
                    let grown = geometry::expand(body, step)?;
                    extra.extend(geometry::intersection(&grown, area)?);
                }
                let extra = geometry::difference(&geometry::normalize(&extra)?, &used)?;
                if extra.is_empty() {
                    continue;
                }
                // A step can span a narrow slit. Admit only growth connected
                // to this front, even when another island is within reach.
                let grown =
                    geometry::normalize(&body.iter().chain(&extra).cloned().collect::<Regions>())?;
                let mut connected = vec![];
                for part in geometry::components(&grown) {
                    if !geometry::intersection(&part, body)?.is_empty() {
                        connected.extend(part);
                    }
                }
                *body = connected;
                used.extend(body.iter().cloned());
                used = geometry::normalize(&used)?;
            }
        }
        let mut merged: Vec<(Regions, BridgeDirection)> = vec![];
        for (area, dir) in groups {
            let close = super::grow(&area, 1)?;
            let mut group = None;
            for (i, (other, d)) in merged.iter().enumerate() {
                let delta = d.0.abs_diff(dir.0);
                if delta.min(180000 - delta) < 10_000
                    && !geometry::intersection(other, &close)?.is_empty()
                {
                    group = Some(i);
                    break;
                }
            }
            if let Some(i) = group {
                merged[i].0.extend(area)
            } else {
                merged.push((area, dir))
            }
        }
        let radius = (0.55 * 0.65 * 1.05 * self.solid as f64).round() as i64;
        let mut out = vec![];
        let mut taken = vec![];
        for (area, direction) in merged {
            let area = geometry::normalize(&area)?;
            let closed = Insets::new(&super::grow(&area, radius)?).at(radius)?;
            let mut material = area;
            material.extend(geometry::difference(&closed, &used)?);
            let area = geometry::difference(
                &geometry::intersection(&geometry::normalize(&material)?, interior)?,
                &taken,
            )?;
            if !area.is_empty() {
                taken.extend(area.iter().cloned());
                out.push(BridgeSurface {
                    area: Artifact::new(area),
                    direction,
                });
            }
        }
        Ok(out)
    }
}
