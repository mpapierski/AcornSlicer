// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PrintObject.cpp 2887–2934 and
//! LayerRegion.cpp 324–405, 716–871, BridgeDetector.hpp 77–121.
//! See the parent module for attribution.
mod air;
use super::{BridgeDirection, BridgeSurface, Detection, Surfaces, footprint, surface_bytes};
use crate::{FillAreas, Regions, geometry, stages::Normalize};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Clone, Hash, Default)]
pub struct BridgeCandidates {
    pub internal: Vec<Regions>,
    pub external: Artifact<Surfaces>,
    pub landings: Artifact<Regions>,
    pub(super) protected: Regions,
    pub(super) interior: Artifact<Regions>,
}

impl BridgeCandidates {
    // The expansion scan only needs material masks. Never add fine
    // external contours to the key shared with internal bridge history.
    pub(super) fn coverage(input: &Artifact<Self>) -> Artifact<Self> {
        if input.external.is_empty() {
            return input.clone();
        }
        let external = input
            .external
            .iter()
            .map(|s| BridgeSurface {
                detail: None,
                ..s.clone()
            })
            .collect();
        Artifact::new(Self {
            external: Artifact::new(external),
            ..(**input).clone()
        })
    }
}

#[derive(Hash)]
struct Find {
    solid: i64,
    over_sparse: bool,
    shell_um: i64,
    wall_pitch_um: i64,
}

type Neighbours = (Artifact<Window<Regions>>, Artifact<Window<Current>>);
type Current = (Artifact<Regions>, Artifact<FillAreas>);

pub(super) fn build(
    opts: &Detection,
    regions: &LayerPort<Regions>,
    interior: &LayerPort<Regions>,
    partition: &LayerPort<FillAreas>,
    projected: &LayerPort<FillAreas>,
) -> LayerPort<BridgeCandidates> {
    let slices = regions.window(-1..=1, Boundary::Empty).unwrap();
    let here = interior.zip(partition);
    let lower = here.window(-1..=-1, Boundary::Empty).unwrap();
    // LayerRegion::process_external_surfaces detects bridge directions
    // before growing the top faces and promoting small sparse remnants.
    // The projected banks matter only for an explicitly classified face
    // off the plate. Keep them out of every other candidate cache key.
    here.zip(&slices.zip(&lower))
        .zip(projected)
        .derive("Bridge inputs", |(layers, projected)| {
            let (current, adjacent) = &**layers;
            let banks = (adjacent.1.at(-1).is_some()
                && projected.internal.is_some()
                && !projected.bottom.is_empty())
            .then(|| projected.clone());
            (current.clone(), adjacent.clone(), banks)
        })
        .map(Find {
            solid: opts.solid.pitch_um,
            over_sparse: opts.over_sparse,
            shell_um: opts.shell_um,
            wall_pitch_um: opts.wall_pitch_um,
        })
}

pub(super) fn dense(fill: &FillAreas) -> Result<Regions> {
    let mut area = (*fill.top).clone();
    area.extend(fill.bottom.iter().cloned());
    if let Some(internal) = &fill.internal {
        area.extend(internal.iter().cloned());
    }
    geometry::normalize(&area)
}

impl Stage for Find {
    type Input = (
        Artifact<Current>,
        Artifact<Neighbours>,
        Option<Artifact<FillAreas>>,
    );
    type Output = BridgeCandidates;
    const NAME: &'static str = "Bridge candidates";
    const VERSION: u32 = 9;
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
    fn run(&self, (current, adjacent, projected): &Self::Input) -> Result<Self::Output> {
        let (interior, fill) = &**current;
        let (slices, lower) = &**adjacent;
        let mut out = BridgeCandidates::default();
        let (Some(below), Some(prev)) = (slices.at(-1), lower.at(-1)) else {
            return Ok(out);
        };
        let (previous_area, prev) = &**prev;
        if fill.top.is_empty()
            && fill.bottom.is_empty()
            && fill.internal.as_ref().is_none_or(|a| a.is_empty())
        {
            return Ok(out);
        }
        let solid = dense(fill)?;
        // Explicit surfaces already contain the opened, clipped bottom
        // face. Recomputing a raw slice difference here would introduce
        // false unsupported edges along the prepared internal boundary.
        let raw;
        let air = if fill.internal.is_some() {
            &*fill.bottom
        } else {
            raw = geometry::difference(&solid, below)?;
            &raw
        };
        if !air.is_empty() {
            // A narrow sparse pocket may admit no wave seed. If it is
            // merged into a larger solid bank first, the surrounding
            // body looks fully anchored and gets the wrong direction.
            let banks = projected.as_deref().unwrap_or(fill);
            out.external = Artifact::new(self.air_surfaces(air, interior, banks)?);
        }
        let p = self.solid;
        if self.over_sparse && !prev.sparse.is_empty() {
            // Remove thin slivers of lower solid before giving supported
            // material a three-pitch margin. Wall bands get the same margin.
            let support = super::grow(&dense(prev)?, -p)?;
            let lower = super::seal(previous_area)?;
            let unsupported = geometry::difference(
                &super::grow(&lower, -3 * p)?,
                &super::grow(&support, 4 * p)?,
            )?;
            let covered = if let Some(area) = &fill.internal {
                (**area).clone()
            } else if let Some(above) = slices.at(1) {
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
                // PrintObject.cpp 2932. Intersections of the closed
                // edges with the original surface are additional sample
                // vertices, even when closing moves an edge by < 1 µm.
                let closed = geometry::FinePolygons::new(&geometry::normalize(&seed)?).close()?;
                let clipped = closed.intersection(&geometry::FinePolygons::new(&component))?;
                let candidate = clipped.into_regions()?;
                if !candidate.is_empty() {
                    out.internal.push(candidate);
                }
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
