// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, LayerRegion.cpp 753–758,
//! PrintObject.cpp 3628–3687 and Fill.cpp 184–192, 458–471, 589–601 (Bambu Lab,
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
    rim: Artifact<FineRegions>,
    air: Vec<Artifact<FineRegions>>,
    spans: Artifact<Regions>,
}

pub(super) fn covered(
    partition: &LayerPort<FillAreas>,
    rim: &LayerPort<Artifact<FineRegions>>,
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
    let spans = b.areas.select("Internal masks", |a| &a.internal_cut);
    source
        .zip(&air.zip(&spans))
        .derive("Solid cuts", |(material, masks)| {
            Covered::new(&material.0, &material.1, &masks.0, &masks.1)
        })
}

impl Covered {
    fn new(
        body: &Artifact<Regions>,
        rim: &Artifact<FineRegions>,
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

    pub(super) fn group(&self) -> Result<(Regions, Option<FinePolygons>)> {
        if !self.has_cuts() && self.rim.is_empty() {
            return Ok((geometry::normalize(&self.body)?, None));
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
            solid = solid.union(&self.rim.polygons())?;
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
        Ok((solid.projected_regions()?, Some(solid)))
    }
}

/// Native contours keyed by the complete printed island, holes included.
/// A split or a change to any hole makes the lookup miss conservatively.
pub(super) type SourceContours = std::collections::BTreeMap<Regions, Artifact<FineRegions>>;

/// Studio tests each parent with its holes before clipping against the
/// no-overlap mask. Keep the matching original for the two turn offsets
/// on wide islands too. Neither use changes the published object grid.
pub(super) fn classify(
    all: &Regions,
    source: Option<FinePolygons>,
    detect: bool,
) -> Result<(Regions, SourceContours, SourceContours)> {
    let mut originals = std::collections::BTreeMap::new();
    if let Some(source) = source {
        for part in source.grid().components() {
            let projected = part.polygons().into_regions()?;
            if projected.len() != part.working_rings().len() {
                continue;
            }
            let mut groups = geometry::components(&projected);
            if groups.len() == 1 && groups[0].len() == projected.len() {
                originals
                    .entry(groups.remove(0))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(part));
            }
        }
    }
    let mut narrow = vec![];
    let mut contours = SourceContours::new();
    let mut bands = SourceContours::new();
    for part in geometry::components(all) {
        // Merges, splits, collapsed holes and duplicate projections have
        // no unique owner. Test the actual printed island in that case.
        let native = originals.remove(&part).flatten();
        if detect {
            let mask = match &native {
                Some(original) => original.polygons(),
                None => FinePolygons::new(&part),
            };
            if mask.miter(-(super::NARROW_RADIUS_UM as f64))?.is_empty() {
                if let Some(native) = native {
                    bands.insert(part.clone(), Artifact::new(native));
                }
                narrow.extend(part);
                continue;
            }
        }
        if let Some(native) = native {
            contours.insert(part, Artifact::new(native));
        }
    }
    Ok((geometry::normalize(&narrow)?, contours, bands))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn narrow(all: &Regions, source: Option<FinePolygons>) -> Result<Regions> {
        Ok(classify(all, source, true)?.0)
    }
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
    fn merge_rim_before_projecting_a_shared_sloping_edge() {
        // At x = 752 µm the shared edge y = 0.3 x meets the bank at
        // 225.60 µm. Rounding just the bank cut to 226 opens a false slit.
        let body = Artifact::new(vec![vec![[0, -1000], [3000, -1000], [3000, 900], [0, 0]]]);
        let bank = FinePolygons::new(&[rect(752, -1000, 3200, 1600)]);
        let cut = |gap| {
            let sparse = vec![[0, gap], [3000, 900 + gap], [3000, 1500], [0, 1500]];
            bank.intersection(&FinePolygons::new(&[sparse]))
                .unwrap()
                .grid()
        };
        let stroke = [[900, 269], [1300, 393]];
        let accepts = |rim| {
            let grouped = Covered::new(&body, &Artifact::new(rim), &[], &Artifact::default());
            geometry::covers_path(&grouped.group().unwrap().0, &stroke).unwrap()
        };
        let exact = cut(0);
        let rounded = exact.polygons().into_regions().unwrap();
        assert!(!accepts(FineRegions::from_regions(&rounded)));
        assert!(accepts(exact));
        // A real 2 µm separation must still interrupt this path.
        assert!(!accepts(cut(2)));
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
            let (grouped, _) = covered.group().unwrap();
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
        let rim = Artifact::new(FineRegions::from_regions(&[rect(5000, 0, 7000, 4000)]));
        let covered = Covered::new(&body, &rim, &[air], &span);
        let (grouped, _) = covered.group().unwrap();
        assert_eq!(geometry::components(&grouped).len(), 3);
        assert!(grouped.contains(&rect(1000, 1000, 2000, 3000)));
        assert!(grouped.contains(&rect(6000, 0, 7000, 4000)));
        assert!(geometry::intersection(&grouped, &span).unwrap().is_empty());
    }

    #[test]
    fn acute_notch_eats_the_last_core_with_studios_miter_limit() {
        let notch = vec![vec![
            [0, 0],
            [8000, 0],
            [8000, 8800],
            [5000, 8800],
            [4000, 6400],
            [3000, 8800],
            [0, 8800],
        ]];
        // Miter 2 would leave a spurious 2 × 0.4 mm core at the notch.
        assert_eq!(narrow(&notch, None).unwrap(), notch);
    }

    #[test]
    fn offset_each_island_with_only_its_own_holes() {
        let mut hole = rect(3500, 3500, 20500, 20500);
        hole.reverse();
        let ring = geometry::normalize(&[rect(0, 0, 24000, 24000), hole]).unwrap();
        let mut all = ring.clone();
        all.push(rect(7000, 7000, 17000, 17000));
        assert_eq!(narrow(&all, Some(FinePolygons::new(&all))).unwrap(), ring);
    }

    #[test]
    fn a_submicron_core_survives_the_bridge_cut() {
        let body = Artifact::new(vec![rect(0, 0, 12000, 9000)]);
        // The clip grows by 10 ticks. After it grows, the remaining
        // width is just below, exactly at or 0.1 µm above 6 mm.
        for shift in [0, 10, 20] {
            let air = bridge(vec![rect(6000, -100, 13000, 9100)], shift);
            let covered = Covered::new(&body, &Artifact::default(), &[air], &Artifact::default());
            let (all, source) = covered.group().unwrap();
            assert_eq!(all, vec![rect(0, 0, 6000, 9000)]);
            assert_eq!(narrow(&all, source).unwrap().is_empty(), shift > 10);
        }
    }

    #[test]
    fn merged_projection_cannot_borrow_a_role_from_either_half() {
        let source = FinePolygons::new(&[
            rect(0, 0, 4999, 10000),
            rect(5001, 0, 10000, 10000),
            rect(13000, 0, 19000, 9000),
        ])
        .project(|[x, y]| {
            [
                match x {
                    499900 => 499990,
                    500100 => 500010,
                    1900000 => 1900010,
                    _ => x,
                },
                y,
            ]
        });
        let all = source.projected_regions().unwrap();
        assert_eq!(all.len(), 2);
        // Two narrow halves now form one wide square. The unrelated
        // 6.0001 mm island retains its unique source and tiny core.
        let (narrow, contours, bands) = classify(&all, Some(source), true).unwrap();
        assert!(bands.is_empty());
        assert!(narrow.is_empty());
        assert_eq!(contours.len(), 1);
        assert!(contours.contains_key(&vec![rect(13000, 0, 19000, 9000)]));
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
                Covered::new(
                    &empty,
                    &Artifact::default(),
                    std::slice::from_ref(&cut),
                    &empty,
                ),
                Covered::new(&body, &Artifact::default(), &[cut], &empty),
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
