// SPDX-License-Identifier: AGPL-3.0-only
//! Port of Bambu Studio v02.09.02.62, PerimeterGenerator::process_classic
//! (938, 1130–1190, 1427–1447). See parent for attribution.
use super::{Classic, ClassicSettings, Perimeters, Regions, inner_walls};
use crate::{
    bead::Line,
    geometry::{self, FinePolygons, FineRegions},
    stages::Normalize,
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TopOneWall {
    #[default]
    Off,
    All,
    Topmost,
}
impl TopOneWall {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "not apply",
            Self::All => "all top",
            Self::Topmost => "topmost",
        }
    }
}

pub struct TopWallBranch {
    pub outer: LayerPort<Perimeters>,
    pub zones: LayerPort<TopWallAreas>,
}

#[derive(Hash)]
pub struct TopWallAreas {
    /// Centreline domain for the remaining inner walls and the gap trial.
    pub inner: Artifact<Regions>,
    // Continue uses the exact cut even when two distinct cuts have the
    // same inspection contour. A clipped island must not round its neighbours.
    centres: Artifact<FineRegions>,
    /// Top infill at zero overlap. Reserve it before cutting interior gaps.
    pub fill: Artifact<Regions>,
    pub single: bool,
}

#[derive(Hash)]
enum Scope {
    Full,
    Single,
    Compare {
        above: Artifact<FineRegions>,
        below: Option<Artifact<FineRegions>>,
    },
}

#[derive(Hash)]
struct Limit {
    correction: super::PitchCorrection,
    outer: Line,
    inner: Line,
    count: u8,
    threshold: u16,
    sparse_width: i64,
    gap_fill: bool,
}

#[derive(Hash)]
struct Continue {
    correction: super::PitchCorrection,
    outer: Line,
    inner: Line,
    count: u8,
}

impl TopWallBranch {
    pub(crate) fn build(
        footprint: &LayerPort<<Classic as Stage>::Input>,
        regions: &LayerPort<Regions>,
        detail: Option<&LayerPort<FineRegions>>,
        settings: ClassicSettings,
        gap_fill: bool,
        config: impl Fn(bool) -> (Classic, i64),
    ) -> (Self, LayerPort<Perimeters>) {
        let first_only = settings.only_one_wall_first_layer;
        let mode = settings.top_one_wall;
        let single = regions.context("One wall on boundary layers", move |schedule, id| {
            (first_only && id.0 == 0) || (mode != TopOneWall::Off && id.0 + 1 == schedule.len())
        });
        let scope = if mode == TopOneWall::All {
            // The profile can disable slice closing. In that case the
            // object-grid outline is the only available source.
            let fallback;
            let source = if let Some(detail) = detail {
                detail
            } else {
                fallback =
                    regions.derive("Wall neighbours", |rings| FineRegions::from_regions(rings));
                &fallback
            };
            let adjacent = source.window(-1..=1, Boundary::Empty).unwrap();
            single
                .zip(&adjacent)
                .derive("Adjacent faces", |(single, adjacent)| {
                    if **single {
                        Scope::Single
                    } else {
                        Scope::Compare {
                            above: adjacent.at(1).expect("non-terminal layer").clone(),
                            below: adjacent.at(-1).cloned(),
                        }
                    }
                })
        } else {
            single.derive("Boundary walls", |&single| {
                if single { Scope::Single } else { Scope::Full }
            })
        };
        let stages = |first| {
            let (c, sparse_width) = config(first);
            let limit = Limit {
                correction: if mode == TopOneWall::All {
                    c.studio.expect("Classic top wall settings").correction
                } else {
                    Default::default()
                },
                outer: c.outer,
                inner: c.inner,
                count: c.count,
                threshold: if mode == TopOneWall::All {
                    settings.top_area_threshold_percent
                } else {
                    0
                },
                sparse_width: if mode == TopOneWall::All {
                    sparse_width
                } else {
                    0
                },
                gap_fill: mode == TopOneWall::All && gap_fill,
            };
            let rest = Continue {
                correction: c.studio.expect("Classic top wall settings").correction,
                outer: c.outer,
                inner: c.inner,
                count: c.count,
            };
            let outer = Classic {
                count: 1,
                inner: Line::default(),
                ..c
            };
            (outer, limit, rest)
        };
        let (outer_first, limit_first, rest_first) = stages(true);
        let (outer, limit, rest) = stages(false);
        let outer = footprint.map_first(outer_first, outer);
        let zones = outer
            .select("Outer centres", |p| &p.centres)
            .zip(&scope)
            .map_first(limit_first, limit);
        let inner = zones.derive("Inner boundary", |z| (z.centres.clone(), z.single));
        let paths = outer.zip(&inner).map_first(rest_first, rest);
        (Self { outer, zones }, paths)
    }
}

impl Stage for Limit {
    type Input = (Artifact<FineRegions>, Artifact<Scope>);
    type Output = TopWallAreas;
    const NAME: &'static str = "Top wall limits";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        if self.sparse_width == 0 {
            return "Boundary layers only".into();
        }
        format!("Top threshold {}% · retain bridge banks", self.threshold)
    }
    fn run(&self, (last, scope): &Self::Input) -> Result<TopWallAreas> {
        let mut out = TopWallAreas {
            inner: Artifact::new(last.polygons().into_regions()?),
            centres: last.clone(),
            fill: Artifact::default(),
            single: matches!(**scope, Scope::Single),
        };
        let Scope::Compare { above, below } = &**scope else {
            return Ok(out);
        };
        if last.is_empty() {
            return Ok(out);
        }
        // PerimeterGenerator.cpp 1134–1190. Do the differences and
        // offsets on the same grid. A rounding step on a thin exposed
        // strip changes its slope and can move a projected shell far
        // inside the layer several layers below.
        let grid = FinePolygons::UNITS_PER_UM;
        let outer = self.correction.scaled(self.outer.pitch_um);
        let half = (outer / 2) as f64 / grid as f64;
        let ext = outer as f64 / grid as f64;
        let inner_span = self.correction.scaled(self.inner.pitch_um) * i64::from(self.count - 1);
        let span = ext.max(self.inner.width_um as f64);
        let threshold = span * f64::from(self.threshold) / 200.;
        // Studio truncates each of the two scaled distances separately.
        let margin = (3 * (self.outer.width_um * grid + inner_span) / 2 - 9 * inner_span / 10)
            as f64
            / grid as f64;
        // Studio clips to the current island *before* thickening its
        // neighbours. A close but disjoint upper wall must not turn a
        // ledge into a covered surface.
        let above = above.scan()?;
        let below = below.as_ref().map(|area| area.scan()).transpose()?;
        let mut inner = vec![];
        let mut fill = vec![];
        for part in last.components() {
            let island = part.polygons();
            let cover = above.adjacent(&part).grow_scan(threshold)?.safety()?;
            let top = island.difference(&cover)?;
            if top.is_empty() {
                inner.push(part);
                continue;
            }

            // Preserve a second perimeter at a bridge bank. The cap and
            // the thin outer fringe both use the original wall boundary.
            let clip = island.grow(-ext)?;
            let cut = top.grow(margin + threshold - half)?.safety()?;
            let mut keep = island.difference(&cut)?;
            if let Some(below) = &below {
                let lower = below.adjacent(&part).safety_scan()?;
                let bridge = island.difference(&lower)?.grow(1.5 * span)?;
                if !bridge.intersection(&keep)?.is_empty() {
                    keep = keep.union(&bridge)?;
                }
            }
            let cap = clip.difference(&keep.safety()?)?;
            let border = island.grow(half - self.sparse_width as f64 / 2.)?;
            fill.extend(border.intersection(&cap.grow(ext / 2.)?)?.into_regions()?);
            keep = keep.intersection(&island)?;
            if self.gap_fill {
                keep = keep.union(&top.difference(&clip)?)?;
            }
            inner.push(keep.grid());
        }
        out.centres = Artifact::new(FineRegions::combine(inner));
        out.inner = Artifact::new(out.centres.polygons().into_regions()?);
        out.fill = Artifact::new(geometry::normalize(&fill)?);
        Ok(out)
    }
    fn bytes(out: &TopWallAreas) -> usize {
        Normalize::bytes(&out.inner) + Normalize::bytes(&out.fill) + out.centres.bytes()
    }
}

impl Stage for Continue {
    type Input = (
        Artifact<Perimeters>,
        Artifact<(Artifact<FineRegions>, bool)>,
    );
    type Output = Perimeters;
    const NAME: &'static str = "Inner walls";
    const VERSION: u32 = 8;
    fn settings(&self) -> String {
        format!("Up to {} inner walls · {}", self.count - 1, self.inner)
    }
    fn run(&self, (outer, inner): &Self::Input) -> Result<Perimeters> {
        inner_walls(
            self.outer,
            self.inner,
            if inner.1 { 1 } else { self.count },
            super::WallScan::from_outer(outer),
            (*inner.0).clone(),
            (*outer.residual).clone(),
            self.correction,
        )
    }
    fn bytes(out: &Perimeters) -> usize {
        Classic::bytes(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ring;

    fn adjacent(contours: &[Ring], part: &[Ring]) -> FinePolygons {
        FinePolygons::new(contours).adjacent(&FineRegions::from_regions(part))
    }

    #[test]
    fn a_cap_cut_on_one_island_preserves_the_other_islands_exact_centres() {
        let covered = FinePolygons::new(&[rect(0, 4000)])
            .grow(0.35)
            .unwrap()
            .grid();
        let bare = FineRegions::from_regions(&[rect(9000, 13000)]);
        let last = Artifact::new(FineRegions::combine(vec![covered.clone(), bare]));
        let neighbours = Scope::Compare {
            above: Artifact::new(FineRegions::from_regions(&[rect(-100, 4100)])),
            below: None,
        };
        let stage = Limit {
            correction: Default::default(),
            outer: Line {
                width_um: 420,
                pitch_um: 377,
            },
            inner: Line {
                width_um: 450,
                pitch_um: 407,
            },
            count: 2,
            threshold: 100,
            sparse_width: 450,
            gap_fill: false,
        };
        let split = stage.run(&(last, Artifact::new(neighbours))).unwrap();
        assert!(!split.fill.is_empty());
        assert_eq!(split.inner.len(), 1);
        assert_eq!(split.centres.working_rings(), covered.working_rings());
        assert_ne!(
            split.centres.working_rings(),
            FineRegions::from_regions(&split.inner).working_rings()
        );
    }

    #[test]
    fn neighbouring_banks_respect_submicrometre_padding_before_offset() {
        let subject = vec![rect(0, 4_000)];
        let beside = vec![vec![[4_000, 0], [8_000, 0], [8_000, 4_000], [4_000, 4_000]]];
        let clipped = |gap: f64| {
            FinePolygons::new(&beside)
                .grow(-gap)
                .unwrap()
                .grid()
                .scan()
                .unwrap()
                .adjacent(&FineRegions::from_regions(&subject))
        };
        // Both would snap to a shared border on the object grid.
        assert!(!clipped(0.10).is_empty());
        assert!(clipped(0.20).is_empty());
    }

    fn rect(min: i64, max: i64) -> Ring {
        vec![[min, min], [max, min], [max, max], [min, max]]
    }

    #[test]
    fn neighbouring_island_is_excluded_before_the_top_threshold() {
        let subject = vec![rect(0, 4_000)];
        let beside = vec![vec![[4_050, 0], [8_000, 0], [8_000, 4_000], [4_050, 4_000]]];
        assert!(
            !FinePolygons::new(&beside)
                .grow(450.)
                .unwrap()
                .intersection(&FinePolygons::new(&subject))
                .unwrap()
                .is_empty()
        );
        assert!(
            adjacent(&beside, &subject)
                .grow_scan(450.)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn enclosing_contour_and_crossing_hole_are_offset_in_opposite_directions() {
        let subject = vec![rect(0, 4_000)];
        let mut hole = rect(500, 3_500);
        hole.reverse();
        let contours = vec![rect(-1_000, 5_000), hole];
        let upper = adjacent(&contours, &subject).grow_scan(450.).unwrap();
        let exposed = FinePolygons::new(&subject).difference(&upper).unwrap();
        assert_eq!(exposed.into_regions().unwrap(), vec![rect(950, 3_050)]);
        let lower = adjacent(&contours, &subject).safety_scan().unwrap();
        let unsupported = FinePolygons::new(&subject).difference(&lower).unwrap();
        assert_eq!(unsupported.into_regions().unwrap(), vec![rect(500, 3_500)]);
    }
}
