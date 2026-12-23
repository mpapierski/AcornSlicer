// SPDX-License-Identifier: AGPL-3.0-only
use super::{Collections, Line, LineRole, Present, Widths, expolygons_bytes};
use crate::{ClassicSettings, Density, Islands, OptionKey, Planning, Speed, Strength, TopOneWall};
use clipper6::ExPolygons;
use pipeline::{Artifact, Boundary, LayerPort, Node, Result, Stage, Window};
use std::sync::Arc;
use studio::Flow;
use studio::arcs;
use studio::extrusion::{Collection, Entity};
use studio::walls::{self, SingleTopWall};

/// What is left inside the walls.
#[derive(Clone, Default, Hash)]
pub(crate) struct Inside {
    /// `fill_expolygons`
    pub fill: ExPolygons,
    /// `fill_no_overlap_expolygons`: the same without the overlap with the walls.
    pub within: ExPolygons,
}

#[derive(Hash)]
pub(crate) struct Perimeters {
    /// One collection of loops for each island.
    pub loops: Artifact<Collections>,
    /// One collection for each path between walls.
    pub gaps: Artifact<Collections>,
    pub inside: Artifact<Inside>,
}

/// `PerimeterGenerator::process_classic()`
#[derive(Clone, Copy, Hash)]
struct Generate {
    walls: u32,
    classic: ClassicSettings,
    overhang_speeds: bool,
    gap_fill: bool,
    /// Without it a hollow part has no gap fill inside its last wall.
    sparse_infill: bool,
    overlap_percent: u8,
    resolution_um: u32,
    /// Width of sparse infill, which decides how far the fill reaches under a single top wall.
    sparse_um: Option<u32>,
}

impl Stage for Generate {
    /// Slices, the islands of the layers around, and flows of outer and inner walls and solid
    /// infill.
    type Input = (Artifact<(Artifact<Islands>, Artifact<Window<Present>>)>, Artifact<[Flow; 3]>);
    type Output = Perimeters;
    const NAME: &'static str = "Classic walls";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "{} walls · single top wall {:?} · {} µm resolution · {}% overlap",
            self.walls, self.classic.top_one_wall, self.resolution_um, self.overlap_percent,
        )
    }
    fn run(&self, (input, flows): &Self::Input) -> Result<Perimeters> {
        let (slices, near) = &**input;
        let near = |offset| near.at(offset).and_then(|p| Some(p.as_ref()?.0.as_slice()));
        super::printable(**flows)?;
        let [external, inner, solid] = **flows;
        let flows = walls::Flows { external, inner, overhang: inner, solid };
        let mm = |um: u32| f64::from(um) / 1000.;
        let settings = walls::Settings {
            walls: self.walls,
            top_one_wall: match self.classic.top_one_wall {
                TopOneWall::Off => SingleTopWall::Off,
                TopOneWall::Topmost => SingleTopWall::Topmost,
                TopOneWall::All => SingleTopWall::AllTop,
            },
            top_area_threshold: f64::from(self.classic.top_area_threshold_percent),
            only_one_wall_first_layer: self.classic.only_one_wall_first_layer,
            thin_walls: self.classic.detect_thin_wall,
            detect_overhangs: self.classic.detect_overhang_wall,
            overhang_speeds: self.overhang_speeds,
            gap_fill: self.gap_fill,
            shortest_gap: mm(self.classic.filter_out_gap_fill_um),
            sparse_infill: self.sparse_infill,
            sparse_width: mm(self.sparse_um.unwrap_or(0)),
            infill_overlap: f64::from(self.overlap_percent),
            resolution: mm(self.resolution_um),
            arcs: true,
        };
        let layer = walls::Layer { slices: &slices.0, lower: near(-1), upper: near(1), flows };
        let out = walls::classic(layer, &settings);
        let alone = |gap: Entity| Collection { entities: vec![gap], no_sort: false };
        Ok(Perimeters {
            loops: Artifact::new(Collections(out.loops)),
            gaps: Artifact::new(Collections(out.gap_fill.into_iter().map(alone).collect())),
            inside: Artifact::new(Inside { fill: out.fill, within: out.fill_no_overlap }),
        })
    }
    fn bytes(out: &Perimeters) -> usize {
        let Inside { fill, within } = &*out.inside;
        let areas = expolygons_bytes(fill) + expolygons_bytes(within);
        size_of::<Perimeters>() + out.loops.bytes() + out.gaps.bytes() + areas
    }
}

/// `simplify_wall_extrusion_path()` and `simplify_infill_extrusion_path()`: paths without
/// needless points, and which parts of them are arcs.
#[derive(Hash)]
pub(super) struct FitArcs {
    pub resolution_um: u32,
}

impl Stage for FitArcs {
    type Input = Collections;
    type Output = Collections;
    const NAME: &'static str = "Arc fitting";
    fn settings(&self) -> String {
        format!("Within {} µm · sparse infill within 40 µm", self.resolution_um)
    }
    fn run(&self, collections: &Collections) -> Result<Collections> {
        let mut out = collections.clone();
        for collection in &mut out.0 {
            arcs::fit_entities(&mut collection.entities, f64::from(self.resolution_um) / 1000.);
        }
        Ok(out)
    }
    fn bytes(out: &Collections) -> usize {
        out.bytes()
    }
}

pub(crate) struct WallBranch {
    pub gaps: LayerPort<Collections>,
    pub inside: LayerPort<Inside>,
    /// Loops with their arcs.
    pub loops: LayerPort<Collections>,
    pub stages: Vec<Arc<Node>>,
}

impl WallBranch {
    pub(super) fn build(
        slices: &crate::slices::SliceBranch,
        lines: &LayerPort<Line>,
        widths: Widths,
        planning: &Planning,
        strength: Strength,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let around = slices.present.window(-1..=1, Boundary::Empty).expect("fixed window");
        let speed = planning.machine.speed;
        let resolution_um = planning.wall_resolution.max_deviation_um;
        let classic = planning.classic.expect("supported settings have Classic walls");
        // `open_top` of the walls.
        let opens = classic.top_one_wall == TopOneWall::All && strength.walls > 1;
        let on_bed = Generate {
            walls: strength.walls.into(),
            classic: ClassicSettings {
                top_area_threshold_percent: if opens { classic.top_area_threshold_percent } else { 0 },
                ..classic
            },
            overhang_speeds: speed.overhang_wall_mm_s.is_some(),
            gap_fill: speed.gap_mm_s > Speed::ZERO,
            sparse_infill: strength.density > Density::NONE,
            overlap_percent: planning.infill_overlap_percent,
            resolution_um,
            sparse_um: opens.then_some(widths.lines.sparse_um),
        };
        let classic = ClassicSettings { only_one_wall_first_layer: false, ..on_bed.classic };
        let roles = [LineRole::Outer, LineRole::Inner, LineRole::Solid];
        let flows = widths.flows(lines, roles);
        let perimeters = slices
            .slices
            .zip(&around)
            .zip(&flows)
            .map_first(on_bed, Generate { classic, ..on_bed });
        reads.lines(&perimeters.node, planning.bead_shape, |first| {
            let mut keys = vec![
                Walls, SingleTopWall, ThinWalls, GapFilter, GapSpeed, OverhangWallSpeed,
                InfillOverlap, WallResolution, Infill,
            ];
            if opens {
                keys.extend([TopAreaThreshold, SparseWidth]);
            }
            if first {
                keys.push(SingleFirstWall);
            }
            keys.extend(roles.map(|role| widths.key(role, first)));
            keys.dedup();
            keys
        });
        let loops = perimeters.select("Wall loops", |p| &p.loops).map(FitArcs { resolution_um });
        reads.bind(&loops.node, [WallResolution]);
        Self {
            gaps: perimeters.select("Gap fill", |p| &p.gaps),
            inside: perimeters.select("Fill area", |p| &p.inside),
            stages: [&perimeters.node, &loops.node].map(Arc::clone).into(),
            loops,
        }
    }
}
