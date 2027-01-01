// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, Fill.cpp 93–109, 460–471.
//! One tool, rectilinear bridges. See the parent module for attribution.
use super::{Detection, Line, Regions, Surfaces, Sweep, footprint, geometry, group_surfaces};
use crate::bead::BeadShape;
use pipeline::{Artifact, Result};

pub(super) fn wins_equal_angle(opts: &Detection) -> bool {
    if opts.settings.thick_external {
        // Studio can merge identical fills. Keep distinct landing checks
        // here and retain the original air bank on an exact tie.
        return false;
    }
    let ratio = f64::from(opts.settings.flow_permille) / 1000.;
    let diameter = ratio.sqrt() as f32 * (opts.settings.nozzle_um as f32 / 1000.);
    let pitch = (f64::from(diameter) + 0.05) as f32;
    (pitch, diameter, diameter) < thin_key(opts.solid, opts.bead_shape, opts.layer_um, ratio)
}

// LayerRegion.cpp 32–46, Flow::with_cross_section. Compare the original
// flow parameters before any island fits its rows. These values only
// determine fill priority. Extrusion accounting remains downstream.
fn thin_key(line: Line, shape: BeadShape, layer_um: u32, ratio: f64) -> (f32, f32, f32) {
    let width = line.width_um as f32 / 1000.;
    let height = layer_um as f32 / 1000.;
    if shape == BeadShape::Rectangular {
        return (line.pitch_um as f32 / 1000., width, height);
    }
    let spacing = line.rounded_spacing_mm(layer_um);
    let loss = 1. - std::f64::consts::FRAC_PI_4;
    let area = (f64::from(height) * (f64::from(width) - f64::from(height) * loss)) as f32;
    let adjusted = (f64::from(area) * ratio) as f32;
    if f64::from(adjusted) < f64::from(area) - 1e-4 {
        let w = width - (area - adjusted) / height;
        if w > height {
            return (w - height * loss as f32, w, height);
        }
        let d = (f64::from(adjusted) / std::f64::consts::PI).sqrt() as f32;
        return (spacing, d, d);
    }
    if f64::from(adjusted) > f64::from(area) + 1e-4 && spacing > 0. {
        let h = adjusted / spacing;
        let w = (f64::from(spacing) + f64::from(h) * loss) as f32;
        return (spacing, w, h);
    }
    (spacing, width, height)
}

pub(super) struct Groups {
    pub internal: Artifact<Regions>,
    pub external: Artifact<Regions>,
    pub internal_surfaces: Artifact<Surfaces>,
    pub external_surfaces: Artifact<Surfaces>,
}

// Protected solids exclude the air bank already. Reserve its possible
// extension into sparse material as well (LayerRegion.cpp 753–759).
pub(super) fn reserve_sparse(
    fill: &geometry::FinePolygons,
    air: &Regions,
) -> Result<geometry::FinePolygons> {
    fill.difference(&geometry::FinePolygons::new(air))
}

fn key(sweep: Sweep) -> (bool, super::BridgeDirection) {
    (sweep.reverse, sweep.axis)
}

impl Groups {
    pub(super) fn assign(
        &mut self,
        spans: &[(Sweep, geometry::FineRegions)],
        body: &Regions,
        wins_equal_angle: bool,
    ) -> Result<()> {
        if self.external.is_empty() || spans.is_empty() || body.is_empty() {
            return Ok(());
        }
        // Only the overlapping bank in classified internal solid changes
        // hands. Keep exposed bottoms with the air landing checks even if
        // a closing operation reached across the unsupported edge.
        let bank = geometry::intersection(body, &self.external)?;
        if bank.is_empty() {
            return Ok(());
        }
        let bank = geometry::FinePolygons::new(&bank);
        let mut order: Vec<_> = spans.iter().collect();
        order.sort_by_key(|(s, _)| std::cmp::Reverse(key(*s)));
        let mut air = (*self.external_surfaces).clone();
        let mut won = Vec::new();
        for &(sweep, ref raw) in order {
            let eligible = raw.polygons().intersection(&bank)?.into_regions()?;
            if eligible.is_empty() {
                continue;
            }
            for other in &mut air {
                let angle = (other.reverse_sweep, other.direction);
                if key(sweep) < angle || (key(sweep) == angle && !wins_equal_angle) {
                    continue;
                }
                let shared = geometry::intersection(&other.area, &eligible)?;
                if !shared.is_empty() {
                    other.area = Artifact::new(geometry::difference(&other.area, &shared)?);
                    won.push((sweep, shared));
                }
            }
        }
        if won.is_empty() {
            return Ok(());
        }
        let accepted = self.internal_surfaces.iter().map(|s| {
            (
                Sweep {
                    axis: s.direction,
                    reverse: s.reverse_sweep,
                },
                (*s.area).clone(),
            )
        });
        let internal = group_surfaces(accepted.chain(won).collect())?;
        self.internal = Artifact::new(footprint(&internal)?);
        self.internal_surfaces = Artifact::new(internal);
        self.external = Artifact::new(footprint(&air)?);
        // Keep indices, including empty groups, so each assigned area
        // can still find its native air contour in the row stage.
        self.external_surfaces = Artifact::new(air);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BridgeDirection, BridgeSurface};
    fn rect(y0: i64, y1: i64) -> Regions {
        vec![vec![[0, y0], [8000, y0], [8000, y1], [0, y1]]]
    }

    fn same_mask(a: &Regions, b: &Regions) {
        assert!(geometry::difference(a, b).unwrap().is_empty());
        assert!(geometry::difference(b, a).unwrap().is_empty());
    }

    #[test]
    fn a_bank_reaching_into_sparse_cannot_be_printed_twice() {
        // The bottom ends at 3 mm and internal solid starts at 3.5 mm.
        // A 400 µm bank and the last 350 µm of a span overlap in sparse.
        let allowed = geometry::FinePolygons::new(&rect(3000, 8000));
        let air = rect(0, 3400);
        let span = geometry::FinePolygons::new(&rect(3050, 7000));
        let available = reserve_sparse(&allowed, &air).unwrap();
        let printed = span
            .intersection(&available)
            .unwrap()
            .into_regions()
            .unwrap();
        assert!(geometry::intersection(&printed, &air).unwrap().is_empty());
        same_mask(&printed, &rect(3400, 7000));
    }

    #[test]
    fn spacing_priority_uses_the_adjusted_thin_flow_before_row_fitting() {
        let shape = BeadShape::Rounded;
        let line = shape.line(500, 200);
        // Same 0.4 mm nozzle, 0.2 mm layers. Studio awards the equal
        // angle to the internal flow at 100%, to the air flow at 95%.
        let at = |r| thin_key(line, shape, 200, r).0;
        assert!((at(1.) - 0.45707965).abs() < 1e-7);
        assert!(at(1.) > 0.45000002);
        assert!((at(0.95) - 0.43422568).abs() < 1e-7);
        assert!(at(0.95) < 0.4398718);
        assert_eq!(at(1.1), at(1.));
    }

    #[test]
    fn only_a_higher_priority_span_can_claim_the_shared_bank() {
        let face = |area: Regions, reverse_sweep| BridgeSurface {
            detail: None,
            area: Artifact::new(area),
            direction: BridgeDirection(0),
            reverse_sweep,
        };
        let raw = geometry::FineRegions::from_regions(&rect(2950, 7000));
        for (reverse, wins_equal_angle, edge) in [
            (false, false, 2950),
            (true, false, 3400),
            (true, true, 2950),
        ] {
            let mut groups = Groups {
                internal: Artifact::new(rect(3400, 7000)),
                external: Artifact::new(rect(0, 3400)),
                internal_surfaces: Artifact::new(vec![face(rect(3400, 7000), true)]),
                external_surfaces: Artifact::new(vec![face(rect(0, 3400), reverse)]),
            };
            let spans = [(Sweep::directed(180_000), raw.clone())];
            groups
                .assign(&spans, &rect(2500, 7000), wins_equal_angle)
                .unwrap();
            assert_eq!(*groups.external, rect(0, edge));
            same_mask(&groups.internal, &rect(edge, 7000));
            assert_eq!(*groups.internal_surfaces[0].area, *groups.internal);
            assert_eq!(*groups.external_surfaces[0].area, *groups.external);
            // Even a winning span may not take the exposed bottom.
            groups
                .assign(
                    &[(
                        Sweep::directed(270_000),
                        geometry::FineRegions::from_regions(&rect(0, 7000)),
                    )],
                    &rect(2500, 7000),
                    false,
                )
                .unwrap();
            assert_eq!(*groups.external, rect(0, 2500));
            same_mask(&groups.internal, &rect(2500, 7000));
            assert!(
                geometry::intersection(&groups.internal, &groups.external)
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
