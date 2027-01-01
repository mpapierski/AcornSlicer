// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PerimeterGenerator.cpp 1399–1448 and
//! Fill.cpp 864 (Bambu Lab, Prusa Research and contributors).
use super::{FillBoundary, Finish, Limit};
use crate::{Regions, geometry::FineRegions, stages::Normalize};
use pipeline::{Artifact, LayerPort, Result, Stage};

pub(crate) struct BandLimit<'a> {
    pub boundary: &'a LayerPort<FillBoundary>,
    pub first: Finish,
    pub normal: Finish,
}

/// Keep the wall limit in its original coordinates for the intersection
/// with each fill surface. The projected mask still limits emitted paths.
#[derive(Default, Hash)]
pub struct BandBoundary {
    pub projected: Artifact<Regions>,
    pub native: Artifact<FineRegions>,
}

impl BandLimit<'_> {
    pub fn build(self, narrow: &LayerPort<Regions>) -> LayerPort<BandBoundary> {
        let Self {
            boundary,
            first,
            normal,
        } = self;
        let flow = boundary.context(
            "Band spacing",
            move |_, id| {
                if id.0 == 0 { first } else { normal }
            },
        );
        boundary
            .zip(&flow)
            .zip(narrow)
            .derive_with_settings(
                "Band boundary inputs",
                format!(
                    "First · {} · Other · {}",
                    first.settings(),
                    normal.settings()
                ),
                |(source, mask)| (!mask.is_empty()).then(|| source.clone()),
            )
            .map(WithoutOverlap)
    }
}

/// A different narrow selection can reuse the same wall limit. An empty
/// selection needs neither the boundary nor the spacing in its cache key.
#[derive(Hash)]
struct WithoutOverlap;
impl Stage for WithoutOverlap {
    type Input = Option<Artifact<(Artifact<FillBoundary>, Artifact<Finish>)>>;
    type Output = BandBoundary;
    const VERSION: u32 = 2;
    const NAME: &'static str = "Band boundary";
    fn settings(&self) -> String {
        "Classic · exclude wall overlap on layers with narrow solids".into()
    }
    fn run(&self, source: &Self::Input) -> Result<BandBoundary> {
        let Some(source) = source else {
            return Ok(BandBoundary::default());
        };
        let (boundary, finish) = &**source;
        let limit = finish.outline(boundary, Limit::Bands)?;
        Ok(BandBoundary {
            projected: Artifact::new(limit.projected_regions()?),
            native: Artifact::new(limit.grid()),
        })
    }
    fn bytes(out: &BandBoundary) -> usize {
        Normalize::bytes(&out.projected) + out.native.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bead::BeadShape,
        classic::PitchCorrection,
        geometry::{self, FinePolygons},
    };
    use pipeline::{Engine, LayerId, LayerSchedule, LayerStack, Port};
    use std::{hash::Hash, sync::atomic::AtomicBool};

    fn wall(waist: i64) -> FillBoundary {
        let lo = 1000 - waist / 2;
        let hi = lo + waist;
        let remainder = FinePolygons::new(&[vec![
            [0, 0],
            [1500, 0],
            [1500, lo],
            [1750, lo],
            [1750, 0],
            [3250, 0],
            [3250, 2000],
            [1750, 2000],
            [1750, hi],
            [1500, hi],
            [1500, 2000],
            [0, 2000],
        ]]);
        FillBoundary {
            raw: Artifact::new(remainder.grow(-203.5).unwrap().into_regions().unwrap()),
            remainder: remainder.grid(),
            cap: Artifact::default(),
            pitch_um: 407,
        }
    }

    fn finish(overlap_percent: u8) -> Finish {
        Finish {
            overlap_percent,
            solid_pitch_um: 377,
            correction: PitchCorrection::new(BeadShape::Rounded, 200),
        }
    }

    #[test]
    fn opened_limit_removes_the_ledge_at_a_collapsed_neck() {
        // Classic contracts by 257.85 µm. The full mask then grows
        // 113.12 µm, the band mask only 54.32 µm. Simply intersecting
        // with a half-wall inset leaves a 58.8 µm ledge at either end.
        let input = wall(510);
        let full = finish(15)
            .run(&input)
            .unwrap()
            .polygons()
            .into_regions()
            .unwrap();
        let direct = geometry::intersection(&input.raw, &full).unwrap();
        let bands = finish(15)
            .outline(&input, Limit::Bands)
            .unwrap()
            .into_regions()
            .unwrap();
        assert_eq!(bands.len(), 2);
        assert!(geometry::contains(&direct[0], [1330, 1000]));
        assert!(!geometry::contains(&bands[0], [1330, 1000]));
        assert!(geometry::contains(&bands[0], [1296, 1000]));
        assert_eq!(
            finish(15)
                .outline(&wall(516), Limit::Bands)
                .unwrap()
                .grid()
                .components()
                .count(),
            1
        );
    }

    #[test]
    fn large_overlap_uses_only_half_a_wall_and_preserves_the_top_cap() {
        let mut input = wall(510);
        let direct = input
            .remainder
            .polygons()
            .miter(-203.53)
            .unwrap()
            .into_regions()
            .unwrap();
        let limit = |input: &FillBoundary| {
            finish(30)
                .outline(input, Limit::Bands)
                .unwrap()
                .into_regions()
                .unwrap()
        };
        assert_eq!(direct.len(), 1);
        assert_eq!(limit(&input), direct);
        let cap = vec![[4000, 0], [4800, 0], [4800, 800], [4000, 800]];
        input.cap = Artifact::new(vec![cap.clone()]);
        let bands = limit(&input);
        assert!(bands.contains(&cap));
        assert_eq!(bands.len(), 2);
    }

    #[test]
    fn only_active_layers_read_the_wall_and_their_own_spacing() {
        fn layers<T: Hash + Send + Sync + 'static>(a: T, b: T) -> LayerPort<T> {
            let layers = LayerStack::new(
                LayerSchedule::new(vec![200, 400]).unwrap(),
                vec![Artifact::new(a), Artifact::new(b)],
            )
            .unwrap();
            Port::source("Stack", Artifact::new(layers)).layers()
        }
        let engine = Engine::new(1 << 20);
        for (neck, percent, shift, expected) in [
            (510, 15, 0, [1, 1]),
            (516, 15, 50, [0, 0]),
            (516, 30, 50, [0, 1]),
            (510, 15, 0, [0, 0]),
        ] {
            let boundary = layers(wall(neck), wall(510));
            let selection = layers(
                vec![],
                vec![vec![
                    [300, 500],
                    [1100, 500],
                    [1100, 1000 + shift],
                    [300, 1000 + shift],
                ]],
            );
            let limit = BandLimit {
                boundary: &boundary,
                first: finish(0),
                normal: finish(percent),
            }
            .build(&selection);
            for (i, miss) in expected.into_iter().enumerate() {
                let run = engine
                    .evaluate(&limit.at(LayerId(i)), &AtomicBool::new(false))
                    .unwrap();
                assert_eq!(run.stats(&limit.node).computed, miss);
                assert_eq!(
                    run.value.projected.len(),
                    if i == 0 {
                        0
                    } else if percent == 15 {
                        2
                    } else {
                        1
                    }
                );
            }
        }
    }
}
