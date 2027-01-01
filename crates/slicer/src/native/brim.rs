// SPDX-License-Identifier: AGPL-3.0-only
//! The brims of all objects, which depend on where the others are.
use super::{
    At, Drawing, Facts, LineRole, Results, Run, Show, StageResult, StageView, Widths, entity_bytes,
};
use crate::slices::SliceBranch;
use crate::stages::{Cuts, Source};
use crate::{
    Heights, Islands, OptionKey, OwnSpeed, Placement, Planning, PrintArea, Ring, Speed, SpeedSettings,
};
use clipper6::ExPolygons;
use pipeline::{Artifact, Port, Result, Stage};
use studio::Flow;
use studio::brim::{self, AutoWidth};
use studio::extrusion::{Entity, Loop, Path, Role, loop_role};

/// `brim_type` and what decides the width of an automatic one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Settings {
    /// Wider, the higher and the narrower an object is, and none below 5 mm.
    pub auto: bool,
    /// Between an object and its brim.
    pub gap_um: u32,
    /// How well the material sticks to the bed: 1000 for PLA.
    pub adhesion_permille: u32,
    /// Counts as one of the speeds of a print even though it has no supports.
    pub support_mm_s: Speed,
}

impl Default for Settings {
    fn default() -> Self {
        Self { auto: true, gap_um: 0, adhesion_permille: 1000, support_mm_s: Speed::new(80) }
    }
}

/// The bottom of an object.
#[derive(Hash)]
pub(crate) struct Bottom {
    /// None if the object has no layers.
    islands: Option<Artifact<Islands>>,
    /// If that may be because its surface is open.
    open: bool,
    /// Cut from the mesh, on the second layer if the first has no room for a line.
    volume: Artifact<Islands>,
}

/// The bottom of an object and the bits of its height in millimetres.
pub(crate) type Standing = (Artifact<Bottom>, Artifact<u64>);

/// The loops of each object's brim, outside in. Unlike the paths of the object they have the
/// coordinates of the machine.
#[derive(Hash)]
pub(crate) struct Brims {
    pub(super) loops: Vec<Vec<Entity>>,
    /// From there to the plate, for the views.
    to_plate: clipper6::Point,
}

/// `islands_area` of `make_brim()`: where the brims are for the machine. `None` without brims.
#[derive(Default, Hash)]
pub(crate) struct BrimAreas(pub Option<Vec<ExPolygons>>);

/// Both results of `make_brim()`, so that a consumer depends on one of them.
#[derive(Hash)]
struct Surrounded {
    loops: Artifact<Brims>,
    areas: Artifact<BrimAreas>,
}

/// `make_brim()` for automatic brims.
#[derive(Hash)]
struct Automatic {
    gap_um: u32,
    adhesion_permille: u32,
    fastest_mm_s: Speed,
    flow: Flow,
    /// `resolution`, in micrometres.
    resolution_um: u32,
    /// Where the bed starts for the machine.
    origin_um: crate::Point,
    /// Where the nozzle that prints can go, see `outline()`.
    bed: Ring,
    excluded: Vec<Ring>,
}

/// The `extruder_printable_area` of the active tool, or else `printable_area`. None if that is
/// the whole rectangle of the bed.
fn outline(area: &PrintArea) -> Option<&Ring> {
    [&area.reach, &area.printable].into_iter().find(|ring| !ring.is_empty())
}

/// `setPrintSpeedTable()`: the fastest of the wall, infill, surface and support speeds, which
/// decides the width of a brim. Studio adds that of small loops only for objects with a value of
/// their own.
fn fastest(s: &SpeedSettings, support_mm_s: Speed) -> Speed {
    let own = [s.inner_wall_mm_s, s.top_mm_s].into_iter().filter_map(OwnSpeed::set);
    own.chain([s.wall_mm_s, s.infill_mm_s, s.skin_mm_s]).fold(support_mm_s, Speed::max)
}

/// None makes no brims.
#[derive(Hash)]
struct Surround(Option<Automatic>);

impl Stage for Surround {
    type Input = (Artifact<Vec<Artifact<Standing>>>, Artifact<Vec<Placement>>);
    type Output = Surrounded;
    const NAME: &'static str = "Brims";
    const VERSION: u32 = 8;
    fn settings(&self) -> String {
        let Some(brim) = &self.0 else { return "Off".into() };
        let mm = |um: i64| um as f64 / 1000.;
        let [x, y] = [0, 1].map(|axis| {
            let along = brim.bed.iter().map(|corner| corner[axis]);
            let [low, high] = [along.clone().min(), along.max()].map(|um| mm(um.unwrap_or_default()));
            format!("{low}–{high}")
        });
        format!(
            "Automatic width · {} mm gap · {:.3} mm line · inside X {x} Y {y} mm",
            mm(brim.gap_um.into()),
            brim.flow.width
        )
    }
    fn run(&self, (objects, placements): &Self::Input) -> Result<Surrounded> {
        let finish = |loops, to_plate, areas| {
            let loops = Artifact::new(Brims { loops, to_plate });
            Ok(Surrounded { loops, areas: Artifact::new(BrimAreas(areas)) })
        };
        // Studio prints nothing at all without the layers of an object.
        let islands = |object: &Artifact<Standing>| {
            object.0.islands.clone().ok_or(if object.0.open {
                "The surface of an object is open, and none of its layers has a closed outline"
            } else {
                "An object is too thin for the first layer"
            })
        };
        let islands = objects.iter().map(islands).collect::<std::result::Result<Vec<_>, _>>()?;
        let Some(own) = &self.0 else {
            return finish(vec![Vec::new(); objects.len()], Default::default(), None);
        };
        let mm = |um: i64| um as f64 / 1000.;
        let corner = |corner: &crate::Point| std::array::from_fn(|i| mm(corner[i] + own.origin_um[i]));
        let settings = brim::Settings {
            auto: AutoWidth {
                adhesion: f64::from(own.adhesion_permille) / 1000.,
                max_speed: own.fastest_mm_s.mm_s(),
            },
            gap: mm(own.gap_um.into()),
            flow: own.flow,
            bed: own.bed.iter().map(corner).collect(),
            excluded: own.excluded.iter().flatten().map(corner).collect(),
        };
        let object = |((standing, islands), placement): ((&Artifact<Standing>, &Artifact<Islands>), &Placement)| {
            let (bottom, height) = &**standing;
            let islands = islands.0.clone();
            let resolution = mm(own.resolution_um.into());
            Ok(brim::Object {
                brimmed: brim::brimmed_islands(&islands, &bottom.volume.0, resolution),
                islands,
                height: f64::from_bits(**height),
                shifts: vec![placement.shift_on(own.origin_um)?],
            })
        };
        let objects = objects.iter().zip(&islands).zip(placements.iter()).map(object).collect::<Result<Vec<_>>>()?;
        let (mm3_per_mm, Flow { width, height, .. }) = (own.flow.mm3_per_mm(), own.flow);
        let entity = |ring| {
            let path = Path::new(Role::Brim, ring, mm3_per_mm, width, height);
            Entity::Loop(Loop { paths: vec![path], role: loop_role::DEFAULT })
        };
        let areas = brim::areas(&objects, &settings);
        let loops = |area| brim::loops(area, own.flow).into_iter().map(entity).collect();
        finish(areas.iter().map(loops).collect(), super::from_machine(own.origin_um), Some(areas))
    }
    fn bytes(out: &Surrounded) -> usize {
        let areas = out.areas.0.iter().flatten().map(super::expolygons_bytes);
        out.loops.loops.iter().flatten().map(entity_bytes).chain(areas).sum()
    }
}

/// Brims are only on the first layer.
impl Results for Port<Brims> {
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>> {
        run.output(self).filter(|_| at.layer.0 == 0).map(StageResult::of)
    }
}

impl Show for Brims {
    fn facts(&self, out: &mut Facts) {
        let with = self.loops.iter().filter(|loops| !loops.is_empty()).count();
        out.say("Objects with a brim", format!("{with} of {}", self.loops.len()));
        out.count("Loops", self.loops.iter().map(Vec::len).sum());
    }
    fn draw(&self, out: &mut Drawing) {
        out.shift(self.to_plate);
        self.loops.iter().for_each(|loops| out.entities(loops));
    }
}

/// What the brim of an object depends on.
pub(super) fn standing(mesh: &Port<Source>, cut: &Port<Cuts>, slices: &SliceBranch) -> Port<Standing> {
    let open = cut.derive("Open surface", |cuts| cuts.open > 0 || cuts.mesh.unbalanced_edges > 0);
    let closed = slices.closed.all().zip(&slices.bed).zip(&open);
    let bottom = slices.outlines.all().zip(&closed).derive("Bottom of the object", |(islands, closed)| {
        let (layers, open) = &**closed;
        let (layers, bed) = &**layers;
        let first = layers.get(**bed).or(layers.first());
        let islands = islands.first().cloned();
        let open = islands.is_none() && **open;
        Bottom { islands, open, volume: first.cloned().unwrap_or_default() }
    });
    let height = mesh.derive("Height of the object", |mesh| {
        mesh.bounds.map_or(0., |b| mesh::ObjectFrame::new(b).depth(b)).to_bits()
    });
    bottom.zip(&height)
}

/// The brims of the plate.
pub(crate) struct BrimBranch {
    pub stage: StageView,
    pub loops: Port<Brims>,
    pub areas: Port<BrimAreas>,
}

impl BrimBranch {
    pub(crate) fn build(
        objects: Vec<Port<Standing>>,
        placements: &Port<Vec<Placement>>,
        planning: &Planning,
        heights: Heights,
        bed_mm: [f32; 2],
        area: &PrintArea,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let widths = Widths::new(planning);
        let first = super::Line { first: true, height: super::mm(heights.first_um) };
        let Settings { auto, gap_um, adhesion_permille, support_mm_s } = planning.brim;
        let whole = || {
            let [x, y] = bed_mm.map(|mm| (f64::from(mm) * 1000.).round() as i64);
            vec![[0, 0], [x, 0], [x, y], [0, y]]
        };
        let automatic = || Automatic {
            gap_um,
            adhesion_permille,
            fastest_mm_s: fastest(&planning.machine.speed, support_mm_s),
            flow: widths.flow(LineRole::Inner, &first),
            resolution_um: super::resolution_um(planning),
            origin_um: planning.job.firmware.origin_um,
            bed: outline(area).cloned().unwrap_or_else(whole),
            excluded: area.excluded.clone(),
        };
        let brims =
            Port::gather(objects).zip(placements).then(Surround(auto.then(automatic)));
        let mut keys = vec![AutoBrim];
        if planning.brim.auto {
            keys.extend(widths.keys(&[LineRole::Inner], true));
            keys.extend([
                BrimGap, FirstLayerHeight, WallResolution, WallSpeed, InnerWallSpeed,
                InfillSpeed, SkinSpeed, TopSpeed, SupportSpeed,
            ]);
            if outline(area).is_none() {
                keys.extend([BedWidth, BedDepth]);
            }
        }
        reads.bind(&brims.node, keys);
        let loops = brims.select("Brim loops", |b| &b.loops);
        Self {
            stage: StageView::new(&brims.node, loops.clone()),
            loops,
            areas: brims.select("Brim areas", |b| &b.areas),
        }
    }
}
