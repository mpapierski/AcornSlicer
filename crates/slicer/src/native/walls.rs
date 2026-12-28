// SPDX-License-Identifier: AGPL-3.0-only
use super::{
    Collections, Detail, Drawing, Facts, Line, LineRole, Look, Present, Show, StageView, Told, Widths,
    expolygons_bytes,
};
use crate::settings::on;
use crate::{ClassicSettings, Density, Islands, OptionKey, Planning, Speed, Strength, Switch, TopOneWall};
use clipper6::ExPolygons;
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};
use studio::Flow;
use studio::arcs;
use studio::extrusion::{Collection, Entity};
use studio::thick::ThickPolyline;
use studio::walls::{self, OpenTops, Room, SingleWall};

/// What is left inside the walls.
#[derive(Clone, Default, Hash)]
pub(crate) struct Inside {
    /// `fill_expolygons`
    pub fill: ExPolygons,
    /// `fill_no_overlap_expolygons`: the same without the overlap with the walls.
    pub within: ExPolygons,
}

fn um_to_mm(um: u32) -> f64 {
    f64::from(um) / 1000.
}

/// The islands of a layer around, None past the ends of the object.
fn island(near: &Window<Islands>, offset: i32) -> Present {
    near.at(offset).cloned()
}

fn lines_bytes(lines: &[ThickPolyline]) -> usize {
    let one = |line: &ThickPolyline| {
        let points = line.line.points.capacity() * size_of::<clipper6::Point>();
        size_of::<ThickPolyline>() + points + line.width.capacity() * size_of::<f64>()
    };
    lines.iter().map(one).sum()
}

/// The external walls of each island.
#[derive(Default, Hash)]
struct Outer(Vec<walls::External>);

impl Show for Outer {
    fn facts(&self, out: &mut Facts) {
        let loops = self.0.iter().flat_map(|walls| walls.loops()).flatten();
        out.some("Outer loops", loops.map(|area| area.contours().count()).sum());
        out.some("Single lines", self.0.iter().map(|walls| walls.thin().len()).sum());
    }
    fn draw(&self, out: &mut Drawing) {
        for walls in &self.0 {
            walls.loops().into_iter().for_each(|loops| out.areas(Look::OuterWall, loops));
            walls.thin().iter().for_each(|line| out.thick(Look::Gap, line));
        }
    }
}

/// `PerimeterGenerator::process_classic()`: the external walls, which are the same whatever is
/// around the layer or inside of them.
#[derive(Hash)]
struct GenerateOuter {
    detail: Detail,
    thin: Told,
}

impl Stage for GenerateOuter {
    /// Slices, the flow of outer walls, and that of inner walls if single lines go where no loop
    /// fits.
    type Input = (Artifact<Islands>, Artifact<(Flow, Option<Flow>)>);
    type Output = Outer;
    const NAME: &'static str = "External walls";
    fn settings(&self) -> String {
        format!("{}{}", self.detail, self.thin.0)
    }
    fn run(&self, (slices, flows): &Self::Input) -> Result<Outer> {
        let (flow, thin_walls) = **flows;
        super::printable([flow].into_iter().chain(thin_walls))?;
        let Detail { arcs, .. } = self.detail;
        Ok(Outer(walls::external(&slices.0, flow, thin_walls, self.detail.mm(), arcs)))
    }
    fn bytes(out: &Outer) -> usize {
        let one = |walls: &walls::External| {
            let loops = walls.loops().map(expolygons_bytes).iter().sum::<usize>();
            size_of::<walls::External>() + loops + lines_bytes(walls.thin())
        };
        out.0.iter().map(one).sum()
    }
}

/// `PerimeterGenerator::process_classic()`: what the layer above leaves open.
#[derive(Hash)]
struct FindOpen {
    threshold_percent: u16,
}

impl Stage for FindOpen {
    /// External walls, the islands of the layer above, and flows of outer and inner walls.
    type Input = (Artifact<(Artifact<Outer>, Artifact<Present>)>, Artifact<[Flow; 2]>);
    type Output = OpenTops;
    const NAME: &'static str = "Open tops";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("Inside the external walls · threshold {}%", self.threshold_percent)
    }
    fn run(&self, (input, flows): &Self::Input) -> Result<OpenTops> {
        let (outer, above) = &**input;
        let Some(above) = &**above else { return Ok(OpenTops::default()) };
        super::printable(**flows)?;
        Ok(walls::open_tops(&outer.0, &above.0, **flows, self.threshold_percent.into()))
    }
    fn bytes(out: &OpenTops) -> usize {
        size_of::<OpenTops>() + out.areas().iter().map(expolygons_bytes).sum::<usize>()
    }
}

impl Show for OpenTops {
    fn facts(&self, out: &mut Facts) {
        let open = self.areas().iter().filter(|areas| !areas.is_empty());
        out.count("Open areas", open.clone().map(Vec::len).sum());
        out.say("Islands with some", format!("{} of {}", open.count(), self.areas().len()));
    }
    fn draw(&self, out: &mut Drawing) {
        self.areas().iter().for_each(|areas| out.areas(Look::Top, areas));
    }
}

/// Where a layer has a single wall. Settings that agree on it give the same walls.
#[derive(Clone, Hash)]
enum Single {
    Nowhere,
    Everywhere,
    /// Where nothing covers it.
    Open(Artifact<OpenTops>),
}

/// What the walls leave of each island.
#[derive(Default, Hash)]
struct Rooms(Vec<Room>);

impl Rooms {
    fn bytes(&self) -> usize {
        let room = |room: &Room| {
            let areas = room.areas().map(expolygons_bytes).iter().sum::<usize>();
            size_of::<Room>() + areas + lines_bytes(room.gaps())
        };
        self.0.iter().map(room).sum()
    }
}

impl Show for Rooms {
    fn facts(&self, out: &mut Facts) {
        out.count("Islands", self.0.len());
    }
    fn draw(&self, out: &mut Drawing) {
        self.0.iter().flat_map(Room::areas).for_each(|areas| out.areas(Look::Area, areas));
    }
}

/// `PerimeterGenerator::process_classic()` without walls.
#[derive(Hash)]
struct LeaveOpen(Detail);

impl Stage for LeaveOpen {
    type Input = Islands;
    type Output = Rooms;
    const NAME: &'static str = "Islands without walls";
    fn settings(&self) -> String {
        format!("0 walls · {}", self.0)
    }
    fn run(&self, slices: &Islands) -> Result<Rooms> {
        Ok(Rooms(walls::open_islands(&slices.0, self.0.mm(), self.0.arcs)))
    }
    fn bytes(out: &Rooms) -> usize {
        size_of::<Rooms>() + out.bytes()
    }
}

#[derive(Hash)]
struct Perimeters {
    /// One collection of loops for each island.
    loops: Artifact<Collections>,
    rooms: Artifact<Rooms>,
}

impl Show for Perimeters {
    fn facts(&self, out: &mut Facts) {
        self.loops.facts(out);
        let rooms = &self.rooms.0;
        out.some("Islands without room inside", rooms.iter().filter(|room| room.is_full()).count());
        out.some("Islands with open tops", rooms.iter().filter(|room| room.is_open()).count());
        out.some("Gaps between walls", rooms.iter().map(|room| room.gaps().len()).sum());
    }
    fn draw(&self, out: &mut Drawing) {
        self.loops.draw(out);
        self.rooms.0.iter().flat_map(Room::gaps).for_each(|gap| out.thick(Look::Gap, gap));
    }
}

/// `PerimeterGenerator::process_classic()`: all walls.
#[derive(Hash)]
struct Generate {
    walls: u32,
    detect_overhangs: bool,
    overhang_speeds: bool,
    gap_fill: bool,
    /// Without it a hollow part has no gap fill inside its last wall.
    sparse_infill: bool,
    detail: Detail,
    /// Where a single one is enough.
    single: Told,
}

impl Stage for Generate {
    /// External walls, the islands of the layer below, and flows of outer and inner walls.
    type Input = (
        Artifact<(Artifact<Outer>, Artifact<Present>)>,
        Artifact<(Artifact<[Flow; 2]>, Artifact<Single>)>,
    );
    type Output = Perimeters;
    const NAME: &'static str = "Classic walls";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        let overhangs = match (self.detect_overhangs, self.overhang_speeds) {
            (false, _) => "ignored",
            (true, false) => "detected",
            (true, true) => "detected, with speeds by their support",
        };
        format!(
            "{} walls{} · gap fill {} · overhangs {overhangs} · {}",
            self.walls,
            self.single.0,
            on(self.gap_fill),
            self.detail
        )
    }
    fn run(&self, (input, lines): &Self::Input) -> Result<Perimeters> {
        let ((outer, below), (flows, single)) = (&**input, &**lines);
        super::printable(**flows)?;
        let [external, inner] = **flows;
        let flows = walls::Flows { external, inner };
        let settings = walls::Settings {
            walls: self.walls,
            detect_overhangs: self.detect_overhangs,
            overhang_speeds: self.overhang_speeds,
            gap_fill: self.gap_fill,
            sparse_infill: self.sparse_infill,
            resolution: self.detail.mm(),
            arcs: self.detail.arcs,
        };
        let single = match &**single {
            Single::Nowhere => SingleWall::Nowhere,
            Single::Everywhere => SingleWall::Everywhere,
            Single::Open(tops) => SingleWall::Open(tops),
        };
        let lower = below.as_ref().as_ref().map(|islands| islands.0.as_slice());
        let layer = walls::Layer { lower, single, flows };
        let out = walls::classic(&outer.0, layer, &settings);
        Ok(Perimeters {
            loops: Artifact::new(Collections(out.loops)),
            rooms: Artifact::new(Rooms(out.rooms)),
        })
    }
    fn bytes(out: &Perimeters) -> usize {
        size_of::<Perimeters>() + out.loops.bytes() + out.rooms.bytes()
    }
}

/// The settings that matter for what a layer has inside its walls.
#[derive(Hash)]
struct Finish {
    /// Gaps too short to fill.
    skipped: Vec<usize>,
    /// Of infill and walls, if there is room for infill inside of some.
    overlap_percent: Option<u8>,
    /// Width of sparse infill, which decides how far the fill reaches under a single top wall.
    sparse_um: Option<u32>,
}

#[derive(Hash)]
struct Insides {
    /// One collection for each path between walls.
    gaps: Artifact<Collections>,
    inside: Artifact<Inside>,
}

impl Show for Insides {
    fn facts(&self, out: &mut Facts) {
        out.count("Areas for infill", self.inside.fill.len());
        self.gaps.facts(out);
    }
    fn draw(&self, out: &mut Drawing) {
        out.areas(Look::Area, &self.inside.fill);
        self.gaps.draw(out);
    }
}

/// `PerimeterGenerator::process_classic()`: gap fill and the area for infill.
#[derive(Hash)]
struct FillInside {
    resolution_um: u32,
    finish: Told,
}

impl Stage for FillInside {
    /// The flows are those of outer and inner walls and solid infill.
    type Input = (Artifact<(Artifact<Rooms>, Artifact<Finish>)>, Artifact<[Flow; 3]>);
    type Output = Insides;
    const NAME: &'static str = "Inside walls";
    fn settings(&self) -> String {
        format!("{} · {} µm resolution", self.finish.0, self.resolution_um)
    }
    fn run(&self, (input, flows): &Self::Input) -> Result<Insides> {
        super::printable(**flows)?;
        let (rooms, finish) = &**input;
        let settings = walls::InsideSettings {
            infill_overlap: finish.overlap_percent.unwrap_or(0).into(),
            sparse_width: um_to_mm(finish.sparse_um.unwrap_or(0)),
            resolution: um_to_mm(self.resolution_um),
        };
        let out = walls::inside(&rooms.0, &finish.skipped, **flows, &settings);
        let alone = |gap: Entity| Collection { entities: vec![gap], no_sort: false };
        Ok(Insides {
            gaps: Artifact::new(Collections(out.gap_fill.into_iter().map(alone).collect())),
            inside: Artifact::new(Inside { fill: out.fill, within: out.fill_no_overlap }),
        })
    }
    fn bytes(out: &Insides) -> usize {
        let Inside { fill, within } = &*out.inside;
        size_of::<Insides>() + out.gaps.bytes() + expolygons_bytes(fill) + expolygons_bytes(within)
    }
}

/// `simplify_wall_extrusion_path()` and `simplify_infill_extrusion_path()`: paths without
/// needless points, and which parts of them are arcs.
#[derive(Hash)]
pub(super) struct FitArcs(pub Detail);

impl Stage for FitArcs {
    type Input = Collections;
    type Output = Collections;
    const NAME: &'static str = "Arc fitting";
    fn settings(&self) -> String {
        let within = self.0.resolution_um;
        match self.0.arcs {
            true => format!("Within {within} µm · sparse infill within 40 µm"),
            false => format!("Off · lines within {within} µm"),
        }
    }
    fn run(&self, collections: &Collections) -> Result<Collections> {
        let mut out = collections.clone();
        for collection in &mut out.0 {
            arcs::simplify_entities(&mut collection.entities, self.0.mm(), self.0.arcs);
        }
        Ok(out)
    }
    fn bytes(out: &Collections) -> usize {
        out.bytes()
    }
}

/// `PerimeterGenerator::overhang_flow`: walls that hang free are bridges.
#[derive(Hash)]
struct BridgeWalls(Told);

impl Stage for BridgeWalls {
    /// Loops, and the flow of bridges if some of them have to change.
    type Input = (Artifact<Collections>, Artifact<Option<Flow>>);
    /// The loops themselves if none have to.
    type Output = Artifact<Collections>;
    const NAME: &'static str = "Overhang lines";
    fn settings(&self) -> String {
        format!("Walls over air are {}", self.0.0)
    }
    fn run(&self, (loops, flow): &Self::Input) -> Result<Artifact<Collections>> {
        let Some(flow) = &**flow else { return Ok(loops.clone()) };
        super::printable([*flow])?;
        let mut out = Collections::clone(loops);
        for island in &mut out.0 {
            walls::bridge_overhangs(&mut island.entities, flow);
        }
        Ok(Artifact::new(out))
    }
    fn bytes(out: &Artifact<Collections>) -> usize {
        size_of::<Artifact<Collections>>() + out.bytes()
    }
}

pub(crate) struct WallBranch {
    pub gaps: LayerPort<Collections>,
    pub inside: LayerPort<Inside>,
    /// Loops with their arcs. Those over air are not bridges yet, which seams do not depend on.
    pub fitted: LayerPort<Collections>,
    /// What gets printed.
    pub loops: LayerPort<Collections>,
    /// Whether the loops change their speed gradually where the support from below changes.
    pub eased: bool,
    /// Whether loops over air can be higher than their layer.
    pub thick_overhangs: bool,
    pub stages: Vec<StageView>,
}

/// The walls of an object, before arcs are fitted to them.
struct Loops {
    paths: LayerPort<Collections>,
    rooms: LayerPort<Rooms>,
    /// Whether there is a single wall where nothing covers a layer.
    opens: bool,
    stages: Vec<StageView>,
}

/// What decides the walls of an object.
struct Outline<'a> {
    slices: &'a crate::slices::SliceBranch,
    lines: &'a LayerPort<Line>,
    widths: Widths,
    planning: &'a Planning,
    classic: ClassicSettings,
    strength: Strength,
    detail: Detail,
}

/// The settings with the widths of some lines, each named once.
fn widths_of(widths: Widths, roles: &[LineRole], first: bool) -> Vec<OptionKey> {
    let mut keys: Vec<_> = roles.iter().map(|&role| widths.key(role, first)).collect();
    keys.dedup();
    keys
}

impl Outline<'_> {
    /// `walls` of at least one.
    fn loops(&self, reads: &mut crate::reads::Reads) -> Loops {
        use OptionKey::*;
        let Self { slices, lines, widths, planning, classic, strength, detail } = *self;
        let around = slices.outlines.window(-1..=1, Boundary::Empty).expect("fixed window");
        let speed = planning.machine.speed;
        let shape = planning.bead_shape;
        let own = [LineRole::Outer, LineRole::Inner];
        let thin_walls = classic.detect_thin_wall;
        let thin = if thin_walls { " · single lines where no loop fits" } else { "" };
        let flows = lines.derive("Flows of external walls", move |line| {
            let inner = || widths.flow(LineRole::Inner, line);
            (widths.flow(LineRole::Outer, line), thin_walls.then(inner))
        });
        let outer = slices.slices.zip(&flows).map(GenerateOuter { detail, thin: Told(thin.into()) });
        reads.lines(&outer.node, shape, |first| {
            let roles = if thin_walls { &own[..] } else { &own[..1] };
            [vec![ThinWalls, WallResolution], widths_of(widths, roles, first)].concat()
        });
        reads.switches(&outer.node, &[Switch::ArcFitting]);
        let flows = widths.flows(lines, own);
        let mut stages = vec![StageView::layers(&outer)];
        let several = strength.walls > 1;
        // `open_top` of the walls.
        let opens = classic.top_one_wall == TopOneWall::All && several;
        let open = if opens {
            let above = around.derive("Islands above", |near| island(near, 1));
            let threshold_percent = classic.top_area_threshold_percent;
            let open = outer.zip(&above).zip(&flows).map(FindOpen { threshold_percent });
            reads.lines(&open.node, shape, |first| {
                [vec![TopAreaThreshold], widths_of(widths, &own, first)].concat()
            });
            stages.push(StageView::layers(&open));
            open
        } else {
            flows.derive("No open tops", |_| OpenTops::default())
        };
        let single = around.zip(&open).derive("Single walls", move |(near, open)| {
            let on_bed = classic.only_one_wall_first_layer && island(near, -1).is_none();
            let on_top = classic.top_one_wall != TopOneWall::Off && island(near, 1).is_none();
            if several && (on_bed || on_top) {
                Single::Everywhere
            } else if opens {
                Single::Open(open.clone())
            } else {
                Single::Nowhere
            }
        });
        let on_top = match classic.top_one_wall {
            TopOneWall::Off => "",
            TopOneWall::All => " · one on tops",
            TopOneWall::Topmost => " · one on the last layer",
        };
        let on_bed = if classic.only_one_wall_first_layer { " · one on the bed" } else { "" };
        let told = if several { format!("{on_top}{on_bed}") } else { String::new() };
        // Tops look for bridges, too.
        let detect_overhangs = classic.detect_overhang_wall;
        let below = if detect_overhangs || opens {
            around.derive("Islands below", |near| island(near, -1))
        } else {
            around.derive("No islands below", |_| None)
        };
        let perimeters = outer.zip(&below).zip(&flows.zip(&single)).map(Generate {
            walls: strength.walls.into(),
            detect_overhangs,
            overhang_speeds: detect_overhangs && speed.overhang_wall_mm_s.is_some(),
            gap_fill: speed.gap_mm_s > Speed::ZERO,
            sparse_infill: strength.density > Density::NONE,
            detail,
            single: Told(told),
        });
        reads.lines(&perimeters.node, shape, |first| {
            let mut keys = vec![Walls, GapSpeed, OverhangWalls, WallResolution, Infill];
            if detect_overhangs {
                keys.push(OverhangWallSpeed);
            }
            if several {
                keys.push(SingleTopWall);
            }
            if several && first {
                keys.push(SingleFirstWall);
            }
            keys.extend(widths_of(widths, &own, first));
            keys
        });
        reads.switches(&perimeters.node, &[Switch::ArcFitting]);
        stages.push(StageView::layers(&perimeters));
        Loops {
            paths: perimeters.select("Wall loops", |p| &p.loops),
            rooms: perimeters.select("Inside of walls", |p| &p.rooms),
            opens,
            stages,
        }
    }

    /// `wall_loops` 0
    fn open(&self, reads: &mut crate::reads::Reads) -> Loops {
        let Self { slices, detail, .. } = *self;
        let rooms = slices.slices.map(LeaveOpen(detail));
        reads.bind(&rooms.node, [OptionKey::Walls, OptionKey::WallResolution]);
        reads.switches(&rooms.node, &[Switch::ArcFitting]);
        Loops {
            paths: slices.slices.derive("No walls", |_| Collections::default()),
            stages: vec![StageView::layers(&rooms)],
            opens: false,
            rooms,
        }
    }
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
        let detail = Detail::new(planning);
        let classic = planning.classic.expect("supported settings have Classic walls");
        let outline = Outline { slices, lines, widths, planning, classic, strength, detail };
        let walled = strength.walls > 0;
        let Loops { paths, rooms, opens, mut stages } =
            if walled { outline.loops(reads) } else { outline.open(reads) };
        let (overlap_percent, sparse_um) = (planning.infill_overlap_percent, widths.lines.sparse_um);
        let shortest_um = classic.filter_out_gap_fill_um;
        let finish = rooms.derive("Finish inside walls", move |Rooms(rooms)| Finish {
            skipped: walls::short_gaps(rooms, um_to_mm(shortest_um)),
            overlap_percent: rooms.iter().any(Room::is_lined).then_some(overlap_percent),
            sparse_um: rooms.iter().any(Room::is_open).then_some(sparse_um),
        });
        // Nothing reads the flows of walls that are not there.
        let (told, roles) = if walled {
            let told = format!("Fills gaps from {shortest_um} µm · infill overlaps by {overlap_percent}%");
            (told, [LineRole::Outer, LineRole::Inner, LineRole::Solid])
        } else {
            ("No walls".into(), [LineRole::Solid; 3])
        };
        let insides =
            rooms.zip(&finish).zip(&widths.flows(lines, roles)).map(FillInside { resolution_um: detail.resolution_um, finish: Told(told) });
        reads.lines(&insides.node, planning.bead_shape, |first| {
            let mut keys = vec![WallResolution];
            if walled {
                keys.extend([GapFilter, InfillOverlap]);
            }
            if opens {
                keys.push(SparseWidth);
            }
            keys.extend(widths_of(widths, &roles, first));
            keys
        });
        stages.push(StageView::layers(&insides));
        let (fitted, loops) = if walled {
            let fitted = paths.map(FitArcs(detail));
            reads.bind(&fitted.node, [WallResolution]);
            reads.switches(&fitted.node, &[Switch::ArcFitting]);
            let bridge = move |(loops, line): &(Artifact<Collections>, Artifact<Line>)| {
                let [usual, bridge] =
                    [widths.flow(LineRole::Inner, line), widths.bridge(LineRole::Inner, line)];
                let hangs = || loops.0.iter().any(|island| walls::has_overhangs(&island.entities));
                (bridge != usual && hangs()).then_some(bridge)
            };
            let bridge = fitted.zip(lines).derive("Walls over air", bridge);
            let bridged = fitted.zip(&bridge).map(BridgeWalls(Told(widths.describe_bridges())));
            reads.lines(&bridged.node, planning.bead_shape, |first| {
                vec![BridgeFlow, ThickBridges, widths.key(LineRole::Inner, first)]
            });
            stages.extend([StageView::layers(&fitted), StageView::layers(&bridged)]);
            (fitted, bridged.select("Walls and overhangs", |loops| loops))
        } else {
            (paths.clone(), paths)
        };
        Self {
            gaps: insides.select("Gap fill", |p| &p.gaps),
            inside: insides.select("Fill area", |p| &p.inside),
            eased: walled && classic.detect_overhang_wall,
            stages,
            fitted,
            loops,
            thick_overhangs: walled && widths.thick_bridges(),
        }
    }
}
