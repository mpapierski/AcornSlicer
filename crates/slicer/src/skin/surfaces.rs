// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::detect_surfaces_type
//! and LayerRegion::process_external_surfaces (Bambu Lab, Prusa Research
//! and contributors). Projected shell depth and exposed faces are distinct.
use super::{FillAreas, SplitFill};
use crate::{
    Regions,
    geometry::{self, FinePolygons},
};
use pipeline::{Artifact, Result, Stage, Window};

/// `top_surface_pattern`
#[derive(Clone, Copy, Hash, Default, PartialEq, Eq, Debug)]
pub enum TopPattern {
    #[default]
    Rectilinear,
    /// Only Studio's order knows these.
    Monotonic,
    MonotonicLines,
}

/// Enable explicit exterior surface processing independently of the wall generator.
#[derive(Clone, Copy, Hash, Default, PartialEq, Eq, Debug)]
pub struct SurfaceSettings {
    /// Minimum net area of a sparse island, in thousandths of a square millimetre.
    pub minimum_sparse_area_milli_mm2: u32,
    pub top_pattern: TopPattern,
    pub monotonic_bottom: bool,
    /// Use monotonic turns in internal islands directly supporting a broad top.
    pub monotonic_sub_top: bool,
}
#[derive(Hash)]
pub(crate) struct Prepare {
    pub minimum_sparse_area_milli_mm2: u32,
    pub top: bool,
    pub bottom: bool,
    pub opening_um: i64,
    pub projected: bool,
}
#[derive(Hash)]
pub(crate) struct Faces {
    pub minimum_sparse_area_milli_mm2: u32,
    pub shell_um: i64,
    pub wall_pitch_um: i64,
    pub solid_pitch_um: i64,
}

/// PrintObject::detect_surfaces_type. Keep the untrimmed face available
/// to consumers that need to form its complement before the fill clip.
pub(crate) fn opened_face(
    section: &FinePolygons,
    adjacent: &Regions,
    opening_um: i64,
) -> Result<FinePolygons> {
    let radius = opening_um as f64;
    section
        .difference(&FinePolygons::new(adjacent).safety()?)?
        .grow(-radius)?
        .grow(radius)
}

impl Stage for Prepare {
    type Input = (
        Artifact<(Artifact<Regions>, Artifact<super::Masks>)>,
        Artifact<Window<Regions>>,
    );
    type Output = FillAreas;
    const NAME: &'static str = "Prepare surfaces";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "Top {} · bottom {} · opening {} µm · minimum sparse {:.3} mm²",
            self.top,
            self.bottom,
            self.opening_um,
            self.minimum_sparse_area_milli_mm2 as f64 / 1000.
        )
    }
    fn run(&self, (layer, slices): &Self::Input) -> Result<FillAreas> {
        let (interior, masks) = &**layer;
        let exposed = |offset, enabled: bool, mask: &Regions| -> Result<Regions> {
            if !enabled || interior.is_empty() || mask.is_empty() {
                return Ok(vec![]);
            }
            let Some(other) = slices.at(offset) else {
                return Ok((**interior).clone());
            };
            // The mask is a conservative rejection test. It may include
            // projected skin depth. Only the adjacent slice determines
            // the exposed face. Use Studio's safety offset and keep the
            // opening on the working grid through the interior clip.
            let here = FinePolygons::new(slices.at(0).expect("current layer"));
            opened_face(&here, other, self.opening_um)?
                .intersection(&FinePolygons::new(interior))?
                .into_regions()
        };
        // A membrane belongs to the lower face so it can still bridge.
        let bottom = exposed(-1, self.bottom, &masks.1)?;
        let top = geometry::difference(&exposed(1, self.top, &masks.0)?, &bottom)?;
        let rest = geometry::difference(&geometry::difference(interior, &bottom)?, &top)?;
        // With vertical projection disabled, retain the requested horizontal skin depth.
        let (internal, sparse) = if self.projected {
            let mut covered = (*masks.0).clone();
            covered.extend(masks.1.iter().cloned());
            let internal = geometry::intersection(&rest, &geometry::normalize(&covered)?)?;
            let sparse = geometry::difference(&rest, &internal)?;
            (internal, sparse)
        } else {
            (vec![], rest)
        };
        partition(
            top,
            bottom,
            internal,
            Artifact::new(sparse),
            self.minimum_sparse_area_milli_mm2,
        )
    }
    fn bytes(out: &FillAreas) -> usize {
        SplitFill::bytes(out)
    }
}

impl Stage for Faces {
    type Input = (Artifact<FillAreas>, Artifact<Regions>);
    type Output = FillAreas;
    const NAME: &'static str = "Expand surfaces";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        format!(
            "Shell {} µm · wall pitch {} µm · solid pitch {} µm · minimum sparse {:.3} mm²",
            self.shell_um,
            self.wall_pitch_um,
            self.solid_pitch_um,
            self.minimum_sparse_area_milli_mm2 as f64 / 1000.
        )
    }
    fn run(&self, (fill, interior): &Self::Input) -> Result<FillAreas> {
        let mut internal = fill.internal.as_deref().expect("prepared material").clone();
        let bottom = (*fill.bottom).clone();
        let mut top = (*fill.top).clone();
        let mut sparse = fill.sparse.clone();
        if !top.is_empty() && self.shell_um > 0 {
            // Propagate only through connected portions of a receiving
            // island. Keep the waves on the working grid until the close.
            let seeds: Vec<_> = geometry::components(&top)
                .iter()
                .map(|seed| FinePolygons::new(seed))
                .collect();
            let mut merged = FinePolygons::new(&top);
            let reach = self.shell_um as f64 * std::f64::consts::SQRT_2;
            for (zone, distance) in [(&internal, reach), (&*sparse, self.wall_pitch_um as f64)] {
                for part in geometry::components(zone) {
                    let bank = FinePolygons::new(&part);
                    for seed in &seeds {
                        if let Some(front) = seed.wave(&bank, distance)? {
                            merged = merged.union(&front)?;
                        }
                    }
                }
            }
            let close = 0.55 * 0.65 * 1.05 * self.solid_pitch_um as f64;
            top = merged
                .grow(close)?
                .grow(-close)?
                .intersection(&FinePolygons::new(interior))?
                .difference(&FinePolygons::new(&bottom))?
                .into_regions()?;
            internal = geometry::difference(&internal, &top)?;
            sparse = Artifact::new(geometry::difference(&sparse, &top)?);
        }

        partition(
            top,
            bottom,
            internal,
            sparse,
            self.minimum_sparse_area_milli_mm2,
        )
    }
    fn bytes(out: &FillAreas) -> usize {
        SplitFill::bytes(out)
    }
}

// Studio tests net island area once before reinforcement and once after
// exterior growth. The second pass catches pockets separated by the waves.
fn partition(
    top: Regions,
    bottom: Regions,
    mut internal: Regions,
    mut sparse: Artifact<Regions>,
    minimum: u32,
) -> Result<FillAreas> {
    if minimum > 0 && !sparse.is_empty() {
        let threshold = i128::from(minimum) * 2_000;
        let mut selected = vec![];
        for part in geometry::components(&sparse) {
            if part.iter().map(|r| geometry::twice_area(r)).sum::<i128>() <= threshold {
                selected.extend(part);
            }
        }
        if !selected.is_empty() {
            sparse = Artifact::new(geometry::difference(&sparse, &selected)?);
            internal.extend(selected);
            internal = geometry::normalize(&internal)?;
        }
    }
    Ok(FillAreas {
        top: Artifact::new(top),
        bottom: Artifact::new(bottom),
        internal: Some(Artifact::new(internal)),
        sparse,
    })
}
