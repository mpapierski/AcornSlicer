// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, LayerRegion.cpp 753–758,
//! PrintObject.cpp 3628–3687 and Fill.cpp 458–471 (Bambu Lab,
//! Prusa Research and contributors).
use crate::{
    BridgeSurface, FillAreas, Regions,
    bridge::Preparation,
    geometry::{self, FinePolygons, FineRegions},
};
use pipeline::{Artifact, LayerPort, Result};

/// The coverage scan feeds later bridge layers. Keep the precise contours
/// local to this layer's fill grouping, independent of angles and row fits.
#[derive(Hash)]
pub(super) struct Covered {
    body: Artifact<Regions>,
    rim: Artifact<Regions>,
    air: Vec<Artifact<FineRegions>>,
    spans: Artifact<Regions>,
}

pub(super) fn covered(
    partition: &LayerPort<FillAreas>,
    rim: &LayerPort<Regions>,
    bridges: Option<&Preparation>,
) -> LayerPort<Covered> {
    let source = partition
        .select("Internal solid", |s| {
            s.internal.as_ref().expect("classified material")
        })
        .zip(rim);
    let Some(b) = bridges else {
        return source.derive("Uncut solid", |(body, rim)| {
            Covered::new(body, rim, &[], &Artifact::default())
        });
    };
    let air = b.candidates.select("Air masks", |s| &s.external);
    let spans = b.areas.select("Internal masks", |a| &a.internal);
    source
        .zip(&air.zip(&spans))
        .derive("Solid cuts", |(material, masks)| {
            Covered::new(&material.0, &material.1, &masks.0, &masks.1)
        })
}

impl Covered {
    fn new(
        body: &Artifact<Regions>,
        rim: &Artifact<Regions>,
        air: &[BridgeSurface],
        spans: &Artifact<Regions>,
    ) -> Self {
        let active = !body.is_empty() || !rim.is_empty();
        let air = if active {
            air.iter()
                .map(|s| {
                    s.detail
                        .clone()
                        .unwrap_or_else(|| Artifact::new(FineRegions::from_regions(&s.area)))
                })
                .collect()
        } else {
            vec![]
        };
        Self {
            body: body.clone(),
            rim: rim.clone(),
            air,
            spans: if active {
                spans.clone()
            } else {
                Artifact::default()
            },
        }
    }

    pub(super) fn has_cuts(&self) -> bool {
        !self.air.is_empty() || !self.spans.is_empty()
    }

    pub(super) fn group(&self) -> Result<Regions> {
        if !self.has_cuts() && self.rim.is_empty() {
            return geometry::normalize(&self.body);
        }
        // LayerRegion takes the expanded air bridge out of the solid first.
        // Rounding here can join two islands along a sloping boundary.
        let mut solid = FinePolygons::new(&self.body);
        let mut masks = FinePolygons::from_grids(self.air.iter().map(|s| &**s));
        if !self.air.is_empty() {
            solid = solid.difference(&masks)?;
        }
        // PrintObject adds the new support rim before subtracting the
        // internal spans. A rim must never put material back inside one.
        if !self.rim.is_empty() {
            solid = solid.union(&FinePolygons::new(&self.rim))?;
        }
        if !self.spans.is_empty() {
            let internal = FinePolygons::new(&self.spans);
            solid = solid.difference(&internal)?;
            masks.append(internal);
        }
        if !self.spans.is_empty() || !self.rim.is_empty() {
            solid = solid.group_margin()?;
        }
        // Fill.cpp processes bridge groups first. Its 10-tick margin
        // belongs to the clipping masks and never changes bridge rows.
        if self.has_cuts() {
            solid = solid.difference(&masks.group_margin()?)?;
        }
        solid.into_regions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BridgeDirection, Ring, solid::Classified};
    use pipeline::{Engine, LayerId, LayerSchedule, LayerStack, Port};
    use std::{hash::Hash, sync::atomic::AtomicBool};

    fn rect(l: i64, b: i64, r: i64, t: i64) -> Ring {
        vec![[l, b], [r, b], [r, t], [l, t]]
    }

    fn bridge(area: Regions, shift: i64) -> BridgeSurface {
        let detail = FinePolygons::new(&area)
            .project(|[x, y]| [x + shift, y])
            .grid();
        assert_eq!(detail.polygons().into_regions().unwrap(), area);
        BridgeSurface {
            detail: Some(Artifact::new(detail)),
            area: Artifact::new(area),
            direction: BridgeDirection(0),
            reverse_sweep: false,
        }
    }

    #[test]
    fn sloping_side_splits_at_the_bridge_margin_before_projection() {
        // The left side moves 3 µm in 10 mm. The cut starts 1 µm from
        // the origin. Its 0.1 µm margin intersects the side at y=3000.
        // Clipper 6 produces two regions even when the unpadded air
        // mask stops short of the side at y=3100.
        let body = Artifact::new(vec![vec![[0, 0], [10000, 0], [10000, 10000], [3, 10000]]]);
        for end in [3100, 4000] {
            let air = bridge(vec![rect(1, 1850, 10000, end)], 0);
            let covered = Covered::new(&body, &Artifact::default(), &[air], &Artifact::default());
            let grouped = covered.group().unwrap();
            assert_eq!(geometry::components(&grouped).len(), 2);
            assert!(grouped.iter().flatten().any(|&p| p == [1, 3000]));
            assert!(grouped.iter().all(|r| geometry::twice_area(r) > 0));
        }
    }

    #[test]
    fn bridge_holes_keep_their_solid_and_a_span_cuts_the_rim_too() {
        let body = Artifact::new(vec![rect(0, 0, 5000, 4000)]);
        let mut hole = rect(1000, 1000, 2000, 3000);
        hole[1..].reverse();
        let air = bridge(vec![rect(500, 500, 2500, 3500), hole], 0);
        let span = Artifact::new(vec![rect(4000, 0, 6000, 4000)]);
        let rim = Artifact::new(vec![rect(5000, 0, 7000, 4000)]);
        let covered = Covered::new(&body, &rim, &[air], &span);
        let grouped = covered.group().unwrap();
        assert_eq!(geometry::components(&grouped).len(), 3);
        assert!(grouped.contains(&rect(1000, 1000, 2000, 3000)));
        assert!(grouped.contains(&rect(6000, 0, 7000, 4000)));
        assert!(geometry::intersection(&grouped, &span).unwrap().is_empty());
    }

    fn layers<T: Hash + Send + Sync + 'static>(a: T, b: T) -> LayerPort<T> {
        let schedule = LayerSchedule::new(vec![200, 400]).unwrap();
        let layers = LayerStack::new(schedule, vec![Artifact::new(a), Artifact::new(b)]).unwrap();
        Port::source("Stack", Artifact::new(layers)).layers()
    }

    #[test]
    fn detail_only_reclassifies_the_layer_that_uses_it() {
        let engine = Engine::new(1 << 20);
        let body = Artifact::new(vec![rect(0, 0, 10000, 2000)]);
        let empty = Artifact::default();
        let masks = layers(Regions::new(), Regions::new());
        // Both left edges round to 500 µm. Applying the margin first
        // puts them at 499.49 and 499.50 µm on the section grid.
        for (shift, reverse, right, misses) in [
            (-41, false, 499, [1, 1]),
            (-40, false, 500, [0, 1]),
            (-40, true, 500, [0, 0]),
            (-41, true, 499, [0, 0]),
        ] {
            let mut cut = bridge(vec![rect(500, -100, 11000, 2100)], shift);
            cut.reverse_sweep = reverse;
            let source = layers(
                Covered::new(&empty, &empty, std::slice::from_ref(&cut), &empty),
                Covered::new(&body, &empty, &[cut], &empty),
            );
            let groups = masks.zip(&masks).zip(&source).map(Classified {
                detect_narrow: true,
            });
            for (i, miss) in misses.into_iter().enumerate() {
                let r = engine
                    .evaluate(&groups.at(LayerId(i)), &AtomicBool::new(false))
                    .unwrap();
                assert_eq!(r.stats(&groups.node).computed, miss);
                if i == 0 {
                    assert!(r.value.narrow.is_empty() && !r.value.grouped_bridges);
                } else {
                    assert!(r.value.grouped_bridges);
                    assert_eq!(*r.value.narrow, vec![rect(0, 0, right, 2000)]);
                }
            }
        }
    }
}
