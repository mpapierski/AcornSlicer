// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PrintObject.cpp 2887–2934 and
//! LayerRegion.cpp 324–405, 716–871, BridgeDetector.hpp 77–121.
//! See the parent module for attribution.
mod air;
use super::{BridgeDirection, BridgeSurface, Detection, Surfaces, footprint, surface_bytes};
use crate::{
    FillAreas, Regions,
    bead::{BeadShape, Line},
    geometry::{self, FinePolygons, FineRegions},
    stages::Normalize,
};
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

// PrintObject.cpp 2891–2932 and LayerRegion.cpp 829–871 use the same
// flow spacing on Studio's 10 nm grid.
#[derive(Clone, Copy, Hash)]
struct SolidPitch(i64);

impl SolidPitch {
    const SCALE: i64 = geometry::FinePolygons::UNITS_PER_UM;

    fn new(line: Line, shape: BeadShape, height_um: u32) -> Self {
        if shape == BeadShape::Rectangular || line.pitch_um <= 0 {
            return Self(line.pitch_um * Self::SCALE);
        }
        // Flow.cpp 214 and Flow.hpp 68 use float millimetres, then
        // truncate after dividing by the double-precision grid size.
        let spacing = line.rounded_spacing_mm(height_um);
        let mm_per_unit = 1. / (1000. * Self::SCALE as f64);
        Self((f64::from(spacing) / mm_per_unit) as i64)
    }

    fn um(self) -> f64 {
        self.0 as f64 / Self::SCALE as f64
    }

    fn eligible(self, free: &FineRegions, component: &FineRegions) -> bool {
        let area = |r: &FineRegions| {
            r.working_rings()
                .iter()
                .map(|p| geometry::twice_area(p))
                .sum::<i128>()
        };
        let unsupported = area(free);
        // A fully unsupported island is eligible regardless of size.
        unsupported >= area(component) || unsupported > 18 * i128::from(self.0).pow(2)
    }

    fn keep_remnant(self, twice_area: i128) -> bool {
        let p = i128::from(self.0);
        twice_area > 2 * p * p && twice_area < 24_000 * i128::from(Self::SCALE) * p
    }

    fn unsupported(self, previous_area: &Regions, dense: &Regions) -> Result<FinePolygons> {
        // Remove thin slivers before giving lower solids a three-pitch
        // margin. Wall bands get the same margin. Do not snap between
        // offsets, which would change the area used for eligibility.
        let p = self.um();
        let lower = FinePolygons::new(previous_area)
            .miter_close()?
            .miter(-3. * p)?;
        let support = FinePolygons::new(dense).miter(-p)?.miter(4. * p)?;
        lower.difference(&support)
    }

    fn candidate(self, component: &Regions, unsupported: &FinePolygons) -> Result<Regions> {
        let surface = FineRegions::from_regions(component);
        let source = surface.polygons();
        let free = source.intersection(unsupported)?.grid();
        if free.is_empty() || !self.eligible(&free, &surface) {
            return Ok(vec![]);
        }
        let p = self.um();
        let seed = source.intersection(&free.polygons().miter(4. * p)?)?;
        let mut remnants = source.difference(&seed.miter(p)?)?.grid();
        remnants.retain_by_area(|a| self.keep_remnant(a));
        let seed = if remnants.is_empty() {
            seed
        } else {
            seed.union(&remnants.polygons())?
        };
        // Closing and clipping may create extra vertices at which the
        // direction stage samples guides. Project once at the stage boundary.
        seed.miter_close()?
            .candidate_intersection(&source)?
            .into_regions()
    }
}

#[derive(Hash)]
struct Find {
    sparse_pitch: Option<SolidPitch>,
}

type Neighbours = (Artifact<Window<Regions>>, Artifact<Window<Current>>);
type Current = (Artifact<Regions>, Artifact<FillAreas>);

#[derive(Clone, Hash)]
struct Inputs {
    current: Artifact<Current>,
    adjacent: Artifact<Neighbours>,
    air: Option<air::Expansion>,
    banks: Option<Artifact<FillAreas>>,
    native: Option<(Artifact<FineRegions>, i64)>,
}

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
    let pitch = SolidPitch::new(opts.solid, opts.bead_shape, opts.layer_um);
    let expansion = air::Expansion::new(opts, pitch);
    // LayerRegion::process_external_surfaces detects bridge directions
    // before growing the top faces and promoting small sparse remnants.
    // The projected banks matter only for an explicitly classified face
    // off the plate. Keep them out of every other candidate cache key.
    let inputs = here
        .zip(&slices.zip(&lower))
        .zip(projected)
        .derive_with_settings(
            "Bridge inputs",
            expansion.settings(),
            move |(layers, projected)| {
                let (current, adjacent) = &**layers;
                let fill = &current.1;
                // Unclassified faces still need a lower-layer subtraction
                // before we know which part of the dense fill is over air.
                let air = adjacent.1.at(-1).is_some()
                    && (!fill.bottom.is_empty()
                        || (fill.internal.is_none() && !fill.top.is_empty()));
                Inputs {
                    current: current.clone(),
                    adjacent: adjacent.clone(),
                    air: air.then_some(expansion),
                    native: None,
                    banks: (air && projected.internal.is_some() && !projected.bottom.is_empty())
                        .then(|| projected.clone()),
                }
            },
        );
    let inputs = if let Some(classic) = &opts.classic {
        // Match skin::Prepare. Keep fine edits off every layer without
        // a classified air face, including the first physical layer.
        let opening_um = opts.outer.width_um / 10;
        inputs.zip(classic).derive_with_settings(
            "Air direction source",
            format!("Classic fill · {} µm opening", opening_um),
            move |(inputs, fill)| Inputs {
                native: inputs.banks.as_ref().map(|_| (fill.clone(), opening_um)),
                ..(**inputs).clone()
            },
        )
    } else {
        inputs
    };
    inputs.map(Find {
        sparse_pitch: opts.over_sparse.then_some(pitch),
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
    type Input = Inputs;
    type Output = BridgeCandidates;
    const NAME: &'static str = "Bridge candidates";
    const VERSION: u32 = 20;
    fn settings(&self) -> String {
        match self.sparse_pitch {
            Some(p) => format!("air and sparse · {:.2} µm sparse support pitch", p.um()),
            None => "air only".to_owned(),
        }
    }
    fn run(&self, input: &Self::Input) -> Result<Self::Output> {
        let (interior, fill) = &*input.current;
        let (slices, lower) = &*input.adjacent;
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
            let banks = input.banks.as_deref().unwrap_or(fill);
            let expansion = input.air.ok_or("Missing air bridge settings")?;
            let through = if let Some((classic, opening)) = &input.native {
                air::Through::new(
                    classic,
                    slices.at(0).expect("current layer"),
                    below,
                    interior,
                    *opening,
                )?
            } else {
                air::Through::default()
            };
            out.external = Artifact::new(expansion.air_surfaces(air, interior, banks, &through)?);
        }
        if let Some(pitch) = self.sparse_pitch
            && !prev.sparse.is_empty()
        {
            let unsupported = pitch.unsupported(previous_area, &dense(prev)?)?;
            let covered = if let Some(area) = &fill.internal {
                (**area).clone()
            } else if let Some(above) = slices.at(1) {
                geometry::intersection(&solid, above)?
            } else {
                vec![]
            };
            let inner = geometry::difference(&covered, &footprint(&out.external)?)?;
            for component in geometry::components(&inner) {
                let candidate = pitch.candidate(&component, &unsupported)?;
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
            out.landings = if self.sparse_pitch.is_some() && !prev.sparse.is_empty() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline::{Engine, LayerId, LayerSchedule, LayerStack, Port};
    use std::{hash::Hash, sync::atomic::AtomicBool};

    fn rect(x: i64, y: i64, w: i64, h: i64) -> Regions {
        vec![vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]]
    }

    #[test]
    fn native_spacing_uses_the_configured_solid_bead() {
        for (width, height, expected) in [
            (420, 80, 40283),
            (420, 200, 37707),
            (420, 201, 37686),
            (420, 280, 35991),
            (400, 113, 37575),
        ] {
            let shape = BeadShape::Rounded;
            assert_eq!(
                SolidPitch::new(shape.line(width, height), shape, height).0,
                expected
            );
        }
        let flat = BeadShape::Rectangular;
        assert_eq!(SolidPitch::new(flat.line(420, 200), flat, 200).0, 42000);
    }

    #[test]
    fn partial_support_and_remnants_use_strict_area_bounds() {
        let shape = BeadShape::Rounded;
        let p = SolidPitch::new(shape.line(420, 200), shape, 200);
        let component = FineRegions::from_regions(&rect(0, 0, 2000, 2000));
        for (height, accepted) in [(1598, false), (1599, false), (1600, true)] {
            let free = FineRegions::from_regions(&rect(600, 200, 800, height));
            assert_eq!(p.eligible(&free, &component), accepted);
            assert!(p.eligible(&free, &free));
        }
        // 377.07² = 142181.7849 µm² and 12000 × 377.07 = 4524840 µm².
        let lower = 2 * 37_707_i128.pow(2);
        let upper = 2 * 1_200_000 * 37_707;
        assert!(!p.keep_remnant(lower));
        assert!(p.keep_remnant(lower + 1));
        assert!(p.keep_remnant(upper - 1));
        assert!(!p.keep_remnant(upper));
    }

    #[test]
    fn support_margin_is_applied_before_measuring_the_free_patch() {
        let shape = BeadShape::Rounded;
        let p = SolidPitch::new(shape.line(420, 200), shape, 200);
        let component = rect(0, 0, 2000, 2000);
        // The extra 0.21 µm on each side changes the decision even
        // though a direct 800 × 1600 µm free patch is large enough.
        for (height, accepted) in [(1599, false), (1600, false), (1601, true)] {
            let previous = rect(-531, -931, 3062, height + 2262);
            let unsupported = p.unsupported(&previous, &vec![]).unwrap();
            let candidate = p.candidate(&component, &unsupported).unwrap();
            assert_eq!(!candidate.is_empty(), accepted);
        }
    }

    fn layers<T: Hash + Send + Sync + 'static>(a: T, b: T) -> LayerPort<T> {
        let schedule = LayerSchedule::new(vec![200, 400]).unwrap();
        let layers = LayerStack::new(schedule, vec![Artifact::new(a), Artifact::new(b)]).unwrap();
        Port::source("Stack", Artifact::new(layers)).layers()
    }

    #[test]
    fn only_air_directions_read_fine_fill_and_restore_on_undo() {
        let inside = rect(0, 0, 1000, 8000);
        let mut below = rect(-500, -500, 2000, 1500);
        below.extend(rect(-500, 7000, 2000, 1500));
        let regions = layers(below, rect(-500, -500, 2000, 9000));
        let interior = layers(inside.clone(), inside.clone());
        let mut banks = rect(0, 0, 1000, 1000);
        banks.extend(rect(0, 7000, 1000, 1000));
        let partition = layers(
            FillAreas {
                bottom: Artifact::default(),
                internal: Some(Artifact::default()),
                top: Artifact::default(),
                sparse: Artifact::default(),
            },
            FillAreas {
                bottom: Artifact::new(rect(0, 1000, 1000, 6000)),
                internal: Some(Artifact::new(banks)),
                top: Artifact::default(),
                sparse: Artifact::default(),
            },
        );
        let engine = Engine::new(1 << 20);
        let shape = BeadShape::Rounded;
        let mut original = None;
        for (shift, angle, computed) in [(0, 90_000, 1), (-40, 90_003, 1), (0, 90_000, 0)] {
            // Moving one corner 0.4 µm changes the native direction,
            // while every public contour and expansion stays identical.
            let fine = FinePolygons::new(&inside).project(|[x, y]| {
                if x > 0 && y > 0 {
                    [x + shift, y]
                } else {
                    [x, y]
                }
            });
            assert_eq!(fine.projected_regions().unwrap(), inside);
            let fine = fine.grid();
            let opts = Detection {
                guide_grid: None,
                classic: Some(layers(fine.clone(), fine)),
                settings: Default::default(),
                solid: shape.line(420, 200),
                bead_shape: shape,
                layer_um: 200,
                over_sparse: false,
                walls: 2,
                outer: shape.line(420, 200),
                inner: shape.line(450, 200),
            };
            let candidates = build(&opts, &regions, &interior, &partition, &partition);
            let evaluate = |layer| {
                engine
                    .evaluate(&candidates.at(LayerId(layer)), &AtomicBool::new(false))
                    .unwrap()
            };
            assert_eq!(
                evaluate(0).stats(&candidates.node).computed,
                usize::from(original.is_none())
            );
            let run = evaluate(1);
            assert_eq!(run.stats(&candidates.node).computed, computed);
            let [surface] = run.value.external.as_slice() else {
                panic!("expected one through-span")
            };
            assert_eq!((surface.direction.0, surface.reverse_sweep), (angle, false));
            let mask = surface.area.fingerprint();
            assert_eq!(mask, *original.get_or_insert(mask));
        }
    }

    #[test]
    fn only_air_layers_key_the_wall_reach_and_air_pitch() {
        let body = rect(0, 0, 3000, 6000);
        let inside = rect(0, 0, 6000, 6000);
        let bank = rect(3000, 0, 3000, 6000);
        let regions = layers(bank.clone(), inside);
        let partition = layers(
            FillAreas {
                bottom: Artifact::default(),
                internal: Some(Artifact::default()),
                top: Artifact::default(),
                sparse: Artifact::default(),
            },
            FillAreas {
                bottom: Artifact::new(body),
                internal: Some(Artifact::new(bank)),
                top: Artifact::default(),
                sparse: Artifact::default(),
            },
        );
        let engine = Engine::new(1 << 20);
        let shape = BeadShape::Rounded;
        // No sparse detection. All these solid lines round to 377 µm.
        let mut original = None;
        for (height, walls, computed) in [(200, 2, 1), (201, 2, 1), (200, 1, 1), (200, 2, 0)] {
            let opts = Detection {
                guide_grid: None,
                classic: None,
                settings: Default::default(),
                solid: shape.line(420, height),
                bead_shape: shape,
                layer_um: height,
                over_sparse: false,
                walls,
                outer: shape.line(420, height),
                inner: shape.line(450, height),
            };
            let candidates = build(&opts, &regions, &regions, &partition, &partition);
            if height == 200 && walls == 2 {
                let settings = &candidates.node.inputs[0].settings;
                assert!(settings.contains("377.07 µm solid pitch"));
                assert!(settings.contains("994.135 µm shell"));
                assert!(settings.contains("407.07 µm sparse reach"));
            }
            let bed = engine
                .evaluate(&candidates.at(LayerId(0)), &AtomicBool::new(false))
                .unwrap();
            assert_eq!(
                bed.stats(&candidates.node).computed,
                usize::from(original.is_none())
            );
            let run = engine
                .evaluate(&candidates.at(LayerId(1)), &AtomicBool::new(false))
                .unwrap();
            assert_eq!(run.stats(&candidates.node).computed, computed);
            assert_eq!(run.value.external.len(), 1);
            let fingerprint = run.value.external.fingerprint();
            let same = fingerprint == *original.get_or_insert(fingerprint);
            assert_eq!(same, height == 200 && walls == 2);
        }
    }

    #[test]
    fn a_fractional_pitch_edit_rechecks_the_same_geometry_and_undo_hits_cache() {
        // Both heights snap to 377 µm. Their exact margins straddle the area threshold.
        let previous = rect(-531, -931, 3062, 3861);
        let current = rect(0, 0, 2000, 2000);
        let regions = layers(previous.clone(), current.clone());
        let partition = layers(
            FillAreas {
                internal: Some(Artifact::default()),
                sparse: Artifact::new(previous),
                top: Artifact::default(),
                bottom: Artifact::default(),
            },
            FillAreas {
                internal: Some(Artifact::new(current)),
                sparse: Artifact::default(),
                top: Artifact::default(),
                bottom: Artifact::default(),
            },
        );
        let engine = Engine::new(1 << 20);
        for (height, over_sparse, expected, computed) in [
            (200, true, 0, 1),
            (201, true, 1, 1),
            (200, true, 0, 0),
            (200, false, 0, 1),
            (201, false, 0, 0),
        ] {
            let shape = BeadShape::Rounded;
            let opts = Detection {
                guide_grid: None,
                classic: None,
                settings: Default::default(),
                solid: shape.line(420, height),
                bead_shape: shape,
                layer_um: height,
                over_sparse,
                walls: 0,
                outer: Line::default(),
                inner: Line::default(),
            };
            assert_eq!(opts.solid.pitch_um, 377);
            let candidates = build(&opts, &regions, &regions, &partition, &partition);
            if height == 200 && over_sparse {
                assert!(candidates.node.settings.contains("377.07 µm"));
            }
            let run = engine
                .evaluate(&candidates.at(LayerId(1)), &AtomicBool::new(false))
                .unwrap();
            assert_eq!(run.value.internal.len(), expected);
            assert_eq!(run.stats(&candidates.node).computed, computed);
        }
    }
}
