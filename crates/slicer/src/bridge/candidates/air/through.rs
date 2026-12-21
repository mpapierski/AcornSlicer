// SPDX-License-Identifier: AGPL-3.0-only
//! Direction only for an isolated through-span with two straight free
//! edges. Bambu Studio v02.09.02.62, PrintObject.cpp 2147–2154, 2209–2215,
//! LayerRegion.cpp 50–65, 324–355 and BridgeDetector.hpp 77–121.
use super::{BridgeDirection, FinePolygons, Regions, best_normal, geometry};
use geometry::FineRegions;
use pipeline::Result;

type Heading = (BridgeDirection, bool);

struct Vote {
    body: Regions,
    banks: Regions,
    heading: Heading,
}

#[derive(Default)]
pub(in super::super) struct Through(Vec<Vote>);

impl Through {
    pub(in super::super) fn new(
        classic: &FineRegions,
        here: &Regions,
        below: &Regions,
        interior: &Regions,
        opening_um: i64,
    ) -> Result<Self> {
        // Form complementary surfaces BEFORE trimming either to the fill
        // boundary. Subtracting a rounded face from a sloping island may
        // leave a strip connecting its banks along a free edge.
        let section = FinePolygons::new(here);
        let bottom = crate::skin::opened_face(&section, below, opening_um)?;
        let supported = section.difference(&bottom)?;
        let mut votes = Vec::new();
        for part in classic.components() {
            if part.working_rings().len() != 1 {
                continue;
            }
            let domain = part.polygons();
            let projected = domain.projected_regions()?;
            if projected.len() != 1 || !interior.contains(&projected[0]) {
                continue;
            }
            let body = bottom.intersection(&domain)?.grid();
            if body.working_rings().len() != 1 {
                continue;
            }
            let banks = supported.intersection(&domain)?.grid();
            if banks.working_rings().len() != 2 || banks.components().count() != 2 {
                continue;
            }
            let floating = body.polygons().exposed(&banks.polygons())?;
            let Some(heading) = two_edges(&floating) else {
                continue;
            };
            // Reconstruct the public mask independently, exactly as
            // Prepare does. Its projection need not equal a native clip
            // rounded afterwards. Require one whole body and all shores.
            let body = bottom
                .intersection(&FinePolygons::new(&projected))?
                .into_regions()?;
            if body.len() != 1 {
                continue;
            }
            let public = geometry::normalize(&geometry::difference(&projected, &body)?)?;
            // A narrow shore may disappear in projection. Require both
            // to cover real bank area, even if a rounded edge connects them.
            let mut retained = 0;
            for bank in banks.components() {
                let area = bank.polygons().projected_regions()?;
                if !geometry::intersection(&area, &public)?.is_empty() {
                    retained += 1;
                }
            }
            if retained == 2 {
                votes.push(Vote {
                    banks: public,
                    body,
                    heading,
                });
            }
        }
        Ok(Self(votes))
    }

    pub(super) fn heading(&self, body: &Regions, banks: &Regions) -> Result<Option<Heading>> {
        if self.0.is_empty() || body.len() != 1 {
            return Ok(None);
        }
        let body = geometry::normalize(body)?;
        let mut matching = self.0.iter().filter(|v| v.body == body);
        let Some(vote) = matching.next() else {
            return Ok(None);
        };
        if matching.next().is_some() || geometry::normalize(banks)? != vote.banks {
            return Ok(None);
        }
        Ok(Some(vote.heading))
    }
}

fn two_edges(floating: &[[f64; 2]]) -> Option<Heading> {
    let &[a, b] = floating else { return None };
    if a[0] * b[0] + a[1] * b[1] >= 0. {
        return None;
    }
    // Opposing normals give two distinct keys. The pinned libc++ map
    // visits the last insertion first for two keys, and Studio retains
    // the first strict minimum. Do not sort a tie by the sign of -0.0.
    let normals = [b, a].into_iter().map(|[x, y]| {
        let norm = x.hypot(y);
        [y / norm, -x / norm]
    });
    best_normal(normals, floating)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(y: i64, end: i64) -> Regions {
        vec![vec![[0, y], [1000, y], [1000, end], [0, end]]]
    }

    #[test]
    fn through_span_requires_both_banks_and_one_intact_component() {
        let interior = rect(0, 8000);
        let body = rect(1000, 7000);
        let mut banks = rect(0, 1000);
        banks.extend(rect(7000, 8000));
        let source = |fill| Through::new(fill, &interior, &banks, &interior, 42).unwrap();
        let fine = FineRegions::from_regions(&interior);
        let through = source(&fine);
        let mut rotated = body.clone();
        for _ in 0..4 {
            assert_eq!(
                through.heading(&rotated, &banks).unwrap(),
                Some((BridgeDirection(90_000), false))
            );
            rotated[0].rotate_left(1);
        }
        assert_eq!(through.heading(&body, &rect(0, 1000)).unwrap(), None);
        assert_eq!(through.heading(&rect(1001, 7000), &banks).unwrap(), None);
        // A 0.1 µm hole disappears on the public grid.
        let hole = FinePolygons::new(&rect(2500, 4500)).project(|[x, y]| [50_000 + x / 10_000, y]);
        let cut = fine.polygons().difference(&hole).unwrap();
        assert_eq!(cut.projected_regions().unwrap(), interior);
        assert_eq!(source(&cut.grid()).heading(&body, &banks).unwrap(), None);
    }

    #[test]
    fn safety_offset_alone_cannot_supply_a_missing_shore() {
        let interior = rect(0, 8000);
        let here = vec![vec![[-500, -500], [1500, -500], [1500, 8500], [-500, 8500]]];
        let mut below = rect(-500, 0);
        below.extend(rect(8000, 8500));
        let classic = FineRegions::from_regions(&interior);
        let votes = Through::new(&classic, &here, &below, &interior, 42).unwrap();
        assert!(votes.0.is_empty());
    }

    #[test]
    fn rounded_bearing_and_sweep_cross_the_half_turn_together() {
        let a = [600000., -1.];
        let b = [-600000., 1.];
        assert_eq!(two_edges(&[a, b]), Some((BridgeDirection(0), true)));
        assert_eq!(two_edges(&[b, a]), Some((BridgeDirection(0), false)));
    }

    #[test]
    fn opposing_normals_keep_the_first_strict_minimum_in_studio_order() {
        let up = [0., 8000.];
        let down = [0., -6000.];
        assert_eq!(
            two_edges(&[down, up]),
            Some((BridgeDirection(90_000), false))
        );
        assert_eq!(
            two_edges(&[up, down]),
            Some((BridgeDirection(90_000), true))
        );
        // A genuine skew has a unique minimum regardless of insertion order.
        let skew = [1., 8000.];
        assert_eq!(
            two_edges(&[skew, down]),
            Some((BridgeDirection(89_993), false))
        );
        assert_eq!(two_edges(&[skew, down]), two_edges(&[down, skew]));
        assert_eq!(two_edges(&[up]), None);
        assert_eq!(two_edges(&[up, up]), None);
        assert_eq!(two_edges(&[up, up, down]), None);
    }
}
