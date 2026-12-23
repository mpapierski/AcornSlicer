// SPDX-License-Identifier: AGPL-3.0-only
//! The brims of all objects, which depend on where the others are.
use super::{LineRole, Widths, entity_bytes};
use crate::slices::SliceBranch;
use crate::stages::Source;
use crate::{Heights, Islands, OptionKey, OwnSpeed, Placement, Planning, Ring, Speed, SpeedSettings};
use clipper6::ExPolygons;
use pipeline::{Artifact, Node, Port, Result, Stage};
use std::sync::Arc;
use studio::Flow;
use studio::brim::{self, AutoWidth};
use studio::extrusion::{Entity, Loop, Path, Role, loop_role};

/// `brim_type` and what decides the width of an automatic one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Settings {
    /// Wider, the higher and the narrower an object is, and none below 5 mm. Only Studio's
    /// routing prints it.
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
        Self { auto: false, gap_um: 0, adhesion_permille: 1000, support_mm_s: Speed::ZERO }
    }
}

/// The bottom of an object.
#[derive(Hash)]
pub(crate) struct Bottom {
    /// None if the object has no layers.
    islands: Option<Artifact<Islands>>,
    /// Cut from the mesh, on the first layer that was not repaired.
    volume: Artifact<Islands>,
}

/// The bottom of an object and the bits of its height in millimetres.
pub(crate) type Standing = (Artifact<Bottom>, Artifact<u64>);

/// The loops of each object's brim, on the plate and outside in.
#[derive(Hash)]
pub(crate) struct Brims(pub(super) Vec<Vec<Entity>>);

/// `islands_area` of `make_brim()`: where the brims are, on the plate. `None` without brims.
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
    bed_um: [i64; 2],
    excluded: Vec<Ring>,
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
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        let Some(brim) = &self.0 else { return "Off".into() };
        format!(
            "Automatic width · {} mm gap · {:.3} mm line",
            f64::from(brim.gap_um) / 1000.,
            brim.flow.width
        )
    }
    fn run(&self, (objects, placements): &Self::Input) -> Result<Surrounded> {
        let finish = |loops, areas| {
            let (loops, areas) = (Artifact::new(Brims(loops)), Artifact::new(BrimAreas(areas)));
            Ok(Surrounded { loops, areas })
        };
        // Studio prints nothing at all then.
        let Some(islands) = objects.iter().map(|o| o.0.islands.clone()).collect::<Option<Vec<_>>>() else {
            return Err("An object is too thin for the first layer".into());
        };
        let Some(own) = &self.0 else {
            return finish(vec![Vec::new(); objects.len()], None);
        };
        let mm = |um: i64| um as f64 / 1000.;
        let [x, y] = own.bed_um.map(mm);
        let settings = brim::Settings {
            auto: AutoWidth {
                adhesion: f64::from(own.adhesion_permille) / 1000.,
                max_speed: own.fastest_mm_s.mm_s(),
            },
            gap: mm(own.gap_um.into()),
            flow: own.flow,
            bed: vec![[0., 0.], [x, 0.], [x, y], [0., y]],
            excluded: own.excluded.iter().flatten().map(|corner| corner.map(mm)).collect(),
        };
        let object = |((standing, islands), placement): ((&Artifact<Standing>, &Artifact<Islands>), &Placement)| {
            let (bottom, height) = &**standing;
            let islands = islands.0.clone();
            let resolution = mm(own.resolution_um.into());
            Ok(brim::Object {
                brimmed: brim::brimmed_islands(&islands, &bottom.volume.0, resolution),
                islands,
                height: f64::from_bits(**height),
                shifts: vec![placement.shift()?],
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
        finish(areas.iter().map(loops).collect(), Some(areas))
    }
    fn bytes(out: &Surrounded) -> usize {
        let areas = out.areas.0.iter().flatten().map(super::expolygons_bytes);
        out.loops.0.iter().flatten().map(entity_bytes).chain(areas).sum()
    }
}

/// What the brim of an object depends on.
pub(super) fn standing(mesh: &Port<Source>, slices: &SliceBranch) -> Port<Standing> {
    let closed = slices.closed.all().zip(&slices.replaced);
    let bottom = slices.outlines.all().zip(&closed).derive("Bottom of the object", |(islands, closed)| {
        let (layers, replaced) = &**closed;
        let first = layers.get(usize::from(**replaced > 0)).or(layers.first());
        Bottom { islands: islands.first().cloned(), volume: first.cloned().unwrap_or_default() }
    });
    let height = mesh.derive("Height of the object", |mesh| {
        mesh.bounds.map_or(0., |b| mesh::ObjectFrame::new(b).depth(b)).to_bits()
    });
    bottom.zip(&height)
}

/// The brims of the plate.
pub(crate) struct BrimBranch {
    pub stage: Arc<Node>,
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
        excluded: &[Ring],
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let widths = Widths::new(planning);
        let first = super::Line { first: true, height: super::mm(heights.first_um) };
        let Settings { auto, gap_um, adhesion_permille, support_mm_s } = planning.brim;
        let automatic = || Automatic {
            gap_um,
            adhesion_permille,
            fastest_mm_s: fastest(&planning.machine.speed, support_mm_s),
            flow: widths.flow(LineRole::Inner, &first),
            resolution_um: planning.wall_resolution.max_deviation_um,
            bed_um: bed_mm.map(|mm| (f64::from(mm) * 1000.).round() as i64),
            excluded: excluded.to_vec(),
        };
        let brims =
            Port::gather(objects).zip(placements).then(Surround(auto.then(automatic)));
        let width = widths.key(LineRole::Inner, true);
        let mut keys = vec![AutoBrim];
        if planning.brim.auto {
            keys.extend([
                BrimGap, width, FirstLayerHeight, WallResolution, BedWidth, BedDepth, WallSpeed,
                InnerWallSpeed, InfillSpeed, SkinSpeed, TopSpeed, SupportSpeed,
            ]);
        }
        reads.bind(&brims.node, keys);
        Self {
            stage: brims.node.clone(),
            loops: brims.select("Brim loops", |b| &b.loops),
            areas: brims.select("Brim areas", |b| &b.areas),
        }
    }
}
