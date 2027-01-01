//! From the strokes of each object to the moves of the plate: first the deposits, then the ways
//! between them.
use crate::{LayerId, PlatePaths, Point, Segment, SkinPaths, WallPaths};
use mesh::ObjectId;
use crate::native::Strand;
use pipeline::{Artifact, Port, Result, Stage};

/// What decides on the paths and the program beside `Strength`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Planning {
    pub job: crate::JobSettings,
    pub acceleration: crate::AccelerationSettings,
    /// `min_layer_height` of the nozzle, or zero for Studio's default. It decides on the last bits
    /// of the heights of layers.
    pub min_layer_um: u32,
    /// Per-layer morphological closing after cutting. Zero leaves open cracks.
    pub slice_closing_radius_um: u32,
    pub bridges: crate::BridgeSettings,
    /// What decides on Classic walls and the gaps between them.
    pub classic: crate::ClassicSettings,
    pub surfaces: crate::SurfaceSettings,
    pub vertical_shell: crate::VerticalShell,
    pub detect_narrow_internal_solid_infill: bool,
    pub detect_floating_vertical_shell: bool,
    pub top_shell_thickness_um: u32,
    pub bottom_shell_thickness_um: u32,
    pub reduce_infill_retraction: bool,
    pub widths: LineWidths,
    /// Percentage of the mean adjacent spacing, applied only when walls exist.
    pub infill_overlap_percent: u8,
    pub brim: crate::BrimSettings,
    /// Inward correction on the bed contact layer. Zero disables it.
    pub elephant_foot_um: u32,
    pub wall_resolution: crate::WallResolution,
    pub curves: Curves,
    pub seam: Seam,
    /// Spread overhang penalties along external walls. Random seams do not depend on them.
    pub seam_placement_away_from_overhangs: bool,
    /// Resolved length to trim from the end of each wall. Zero keeps loops closed.
    pub seam_gap_um: u32,
    /// The way around of outer contours. Holes go the other way.
    pub loop_direction: crate::LoopDirection,
    pub sequence: Sequence,
    pub hop: crate::HopSettings,
    pub wipe: crate::WipeSettings,
    pub machine: crate::MachineSettings,
    pub profile: crate::MachineProfile,
    pub gcode: crate::GcodeStyle,
    /// Between a raft and the object. Studio also counts on it below an object that starts above
    /// the bed without a raft. Less than zero for one that is rounded to whole layers, which can
    /// depend on a fraction of a micrometre.
    pub raft_gap_nm: i32,
}

impl Default for Planning {
    /// What Bambu Studio v02.09.02.62 takes for settings that a preset leaves open, from its
    /// PrintConfig.cpp. Widths, shells and most speeds are ours.
    fn default() -> Self {
        Self {
            job: Default::default(),
            acceleration: Default::default(),
            min_layer_um: 0,
            slice_closing_radius_um: 49,
            bridges: Default::default(),
            classic: Default::default(),
            surfaces: Default::default(),
            vertical_shell: Default::default(),
            detect_narrow_internal_solid_infill: true,
            detect_floating_vertical_shell: true,
            top_shell_thickness_um: 0,
            bottom_shell_thickness_um: 0,
            reduce_infill_retraction: false,
            widths: Default::default(),
            infill_overlap_percent: 15,
            brim: Default::default(),
            elephant_foot_um: 0,
            wall_resolution: Default::default(),
            curves: Default::default(),
            seam: Default::default(),
            seam_placement_away_from_overhangs: false,
            // 15% of the nozzle
            seam_gap_um: 60,
            loop_direction: Default::default(),
            sequence: Default::default(),
            hop: Default::default(),
            wipe: Default::default(),
            machine: Default::default(),
            profile: Default::default(),
            gcode: Default::default(),
            raft_gap_nm: 100_000,
        }
    }
}

impl Planning {
    /// `gap_raft_object`, whether there is one.
    pub(crate) fn raft_gap(&self, layer_um: u32) -> bool {
        let gap = f64::from(self.raft_gap_nm.abs()) / 1e6;
        if self.raft_gap_nm < 0 {
            return (gap / (f64::from(layer_um) / 1000.) + 1e-4).round() > 0.;
        }
        gap > 0.
    }

    /// Studio uses the nominal inner width at every perimeter, even on
    /// a layer with only an outer perimeter. Fall back to the nozzle.
    pub fn wall_proximity_um(&self) -> u32 {
        if self.widths.inner_unset {
            self.bridges.nozzle_um
        } else {
            self.widths.inner_um
        }
    }

    /// Whether the printer looks at the first layer before it starts the second.
    pub(crate) fn scans_first_layer(&self) -> bool {
        self.profile.controller.is_some() && self.job.firmware.scan_first_layer
    }
}

/// Resolved physical widths in micrometres. A first-layer override
/// applies to all roles. The normal widths are keyed independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineWidths {
    /// Process line_width used by Auto lift. Role widths are already resolved
    /// at import, so changing this tolerance leaves deposited paths alone.
    pub base_um: u32,
    pub first_um: Option<u32>,
    /// Fills of the first layer.
    pub first_fill_um: Option<u32>,
    pub outer_um: u32,
    pub inner_um: u32,
    /// The preset leaves the width of inner walls open, and `inner_um` is that of all lines.
    pub inner_unset: bool,
    pub solid_um: u32,
    pub top_um: u32,
    pub sparse_um: u32,
}
impl Default for LineWidths {
    fn default() -> Self {
        let width = crate::LINE_WIDTH_UM as u32;
        Self {
            base_um: width,
            first_um: None,
            first_fill_um: None,
            outer_um: width,
            inner_um: width,
            inner_unset: false,
            solid_um: width,
            top_um: width,
            sparse_um: width,
        }
    }
}

/// `enable_arc_fitting`: how curves are written. Not every printer knows arcs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Curves {
    Arcs,
    #[default]
    Lines,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Seam {
    /// Back, in Studio's words.
    Rear,
    #[default]
    Aligned,
    /// Close to the nozzle.
    Nearest,
    Random,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sequence {
    #[default]
    ByLayer,
    ByObject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fill {
    Brim,
    Gap,
    ThinWall,
    InternalBridge,
    Bridge,
    Bottom,
    Top,
    Solid,
    VerticalShell,
    FloatingShell,
    Sparse,
}

/// A stroke of a layer: one of its paths, which `PlacedPaths` has by what they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalPath {
    Wall {
        index: usize,
    },
    Line {
        fill: Fill,
        index: usize,
    },
}

pub type LocalOrder = Vec<LocalPath>;

/// The paths of a layer, for the check of its contact with the one below.
#[derive(Clone, Hash)]
pub(crate) struct LayerPaths {
    pub walls: Artifact<WallPaths>,
    pub wall_beads: Artifact<crate::WallBeads>,
    pub gaps: Artifact<crate::GapPaths>,
    pub sparse: Artifact<crate::SparsePaths>,
    pub top: Artifact<SkinPaths>,
    pub bottom: Artifact<SkinPaths>,
    pub solids: Artifact<crate::SolidPaths>,
    pub internal: Artifact<crate::BridgeLines>,
    pub external: Artifact<crate::BridgeLines>,
}

impl LocalPath {
    fn top_pass(self, top: &SkinPaths) -> Option<usize> {
        match self {
            Self::Line { fill: Fill::Top, index } => top.runs.get(index).map(|run| run.pass),
            _ => None,
        }
    }
}

/// A nonempty layer of one object, addressed by its slot on this plate.
/// Scheduling depends only on these addresses, independent of coordinates.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Visit {
    pub slot: usize,
    pub layer: LayerId,
}
pub type Schedule = Vec<Visit>;

/// The layers of the objects in the order of printing. It depends on which of them print
/// something, and on the route of the nozzle where that decides.
pub(crate) fn schedule(
    branches: &[crate::Branch],
    route: &crate::native::RouteBranch,
    sequence: Sequence,
) -> Port<Schedule> {
    let orders = Port::gather(branches.iter().map(|b| b.order.all()).collect());
    let visits = orders.zip(&route.layers).derive("Visits", |(stacks, layers)| {
        let visits = layers.iter().flat_map(|printed| {
            let layer = printed.step.layer;
            printed.order.iter().map(move |&slot| Visit { slot, layer })
        });
        visits.filter(|visit| !stacks[visit.slot][visit.layer.0].is_empty()).collect()
    });
    visits.then(sequence)
}

/// The material of each deposit of the plate, in the order of printing.
pub(crate) fn strands(branches: &[crate::Branch], schedule: &Port<Schedule>) -> Port<Vec<Strand>> {
    let stacks = Port::gather(branches.iter().map(|b| b.strands.all()).collect());
    stacks.zip(schedule).derive("Scheduled volumes", |(stacks, visits)| {
        let layers = visits.iter().map(|v| &stacks[v.slot][v.layer.0]);
        layers.flat_map(|layer| layer.iter().copied()).collect()
    })
}

impl Sequence {
    /// The objects of a layer may come in any order.
    fn key(self, visit: Visit) -> (usize, usize) {
        match self {
            Self::ByLayer => (visit.layer.0, 0),
            Self::ByObject => (visit.slot, visit.layer.0),
        }
    }

    /// Find a visit without scanning the entire schedule on every frame.
    pub fn index_of(self, schedule: &[Visit], visit: Visit) -> Option<usize> {
        let first = schedule.partition_point(|&v| self.key(v) < self.key(visit));
        let mut near = schedule[first..].iter().take_while(|&&v| self.key(v) == self.key(visit));
        near.position(|&v| v == visit).map(|i| first + i)
    }
}

impl Stage for Sequence {
    type Input = Schedule;
    type Output = Schedule;
    const NAME: &'static str = "Schedule";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        match self {
            Self::ByLayer => "By layer · every object at each height",
            Self::ByObject => "By object · finish each in plate order",
        }
        .into()
    }
    fn run(&self, visits: &Schedule) -> Result<Schedule> {
        // The visits come object by object or in the order of printing, with ascending layers.
        let mut order = visits.clone();
        if *self == Self::ByLayer {
            order.sort_by_key(|&v| self.key(v));
        }
        Ok(order)
    }
    fn bytes(schedule: &Schedule) -> usize {
        schedule.capacity() * size_of::<Visit>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveKind {
    Travel,
    Wall {
        depth: u8,
    },
    /// As thick as a bridge, because nothing is below.
    OverhangWall {
        depth: u8,
    },
    Line(Fill),
}

impl MoveKind {
    pub fn wall_depth(self) -> Option<u8> {
        match self {
            Self::Wall { depth } | Self::OverhangWall { depth } => Some(depth),
            _ => None,
        }
    }
    pub fn is_wall(self) -> bool {
        self.wall_depth().is_some() || self == Self::Line(Fill::ThinWall)
    }
    pub fn is_fill(self) -> bool {
        matches!(self, Self::Line(fill) if !matches!(fill, Fill::Brim | Fill::ThinWall))
    }
}
pub type Position = [i64; 3];

/// Coordinates and widths are in micrometres. Travel belongs to its
/// destination visit. A move starts exactly where the preceding one ended.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Move {
    pub to: Position,
    pub kind: MoveKind,
    pub width_um: i64,
    pub height_um: u32,
    pub object: ObjectId,
    pub layer: LayerId,
}

/// Independent projections keep changing move counts out of thermal keys.
#[derive(Default, Hash)]
pub struct RunIndex {
    pub runs: Artifact<Vec<crate::LayerRun>>,
    pub initial: Artifact<Vec<bool>>,
}
impl RunIndex {
    fn new(runs: Vec<crate::LayerRun>) -> Self {
        let initial = Artifact::new(runs.iter().map(|run| run.layer.0 == 0).collect());
        Self {
            runs: Artifact::new(runs),
            initial,
        }
    }

    /// Runs without moves for the layers among these that print nothing.
    pub(crate) fn with_empty(
        &self,
        layers: impl Iterator<Item = (LayerId, Option<ObjectId>)>,
    ) -> Self {
        let mut own = self.runs.iter().peekable();
        let mut end = 0;
        let run = |(layer, object)| {
            let run = own.next_if(|run| (run.layer, run.object) == (layer, object)).cloned();
            let run = run.unwrap_or(crate::LayerRun { layer, object, moves: end..end });
            end = run.moves.end;
            run
        };
        Self::new(layers.map(run).collect())
    }
}

/// No homing, priming, temperature, clearance or machine assumptions.
#[derive(Default, Hash)]
pub struct PrintPlan {
    pub start: Option<Position>,
    pub moves: Vec<Move>,
    pub travels: usize,
    pub by_layer: Artifact<RunIndex>,
    pub by_object: Artifact<RunIndex>,
    pub endpoints: Artifact<Option<(Position, Position)>>,
}
impl PrintPlan {
    /// Iterate over continuous directed segments in execution order.
    pub fn segments(&self) -> impl Iterator<Item = (Position, &Move)> {
        self.start
            .into_iter()
            .chain(self.moves.iter().map(|m| m.to))
            .zip(&self.moves)
    }

    pub fn start_of(&self, index: usize) -> Option<Position> {
        self.moves.get(index)?;
        if index == 0 {
            self.start
        } else {
            Some(self.moves[index - 1].to)
        }
    }
}

/// A break between two consecutive deposits in execution order. No XYZ
/// travel moves or machine-specific filament amounts have been generated.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Gap {
    pub before_deposit: usize,
    pub from: Position,
    pub to: Position,
    /// Between two rows of a top surface that Studio links without a retraction.
    pub top_link: bool,
}

impl Gap {
    /// From the end of a deposit. Links of top rows are found later.
    pub(crate) fn new(before_deposit: usize, from: Position, to: Position) -> Self {
        Self { before_deposit, from, to, top_link: false }
    }
}

#[derive(Default, Hash)]
pub struct DepositPlan {
    pub start: Option<Position>,
    pub deposits: Vec<Move>,
    pub gaps: Artifact<Vec<Gap>>,
    /// Deposits of each wall, in the order of the print. Two that touch have no gap between them.
    pub wall_loops: Vec<std::ops::Range<usize>>,
    /// The same for loops of gap fill, thin walls and brims.
    pub variable_loops: Vec<std::ops::Range<usize>>,
    /// Rows of top surfaces of the same pass without another stroke between them.
    pub top_passes: Vec<std::ops::Range<usize>>,
}

/// Whether the next row of a top surface is near enough to go there without a lift.
fn short_link([p, q]: Segment, width: i64) -> bool {
    let [x, y] = [0, 1].map(|i| i128::from(p[i]) - i128::from(q[i]));
    width > 0 && p != q && x * x + y * y <= (3 * i128::from(width)).pow(2)
}

impl DepositPlan {
    /// All deposits from `start` on are a loop.
    fn record_loop(&mut self, start: usize) {
        let Some(first) = self.deposits.get(start) else { return };
        let of_kind = match first.kind {
            MoveKind::Wall { .. } | MoveKind::OverhangWall { .. } => &mut self.wall_loops,
            _ => &mut self.variable_loops,
        };
        of_kind.push(start..self.deposits.len());
    }
    pub(crate) fn top_pass_before(&self, end: usize) -> Option<usize> {
        let i = self.top_passes.partition_point(|r| r.end < end);
        self.top_passes
            .get(i)
            .filter(|r| r.start < end)
            .map(|r| r.start)
    }

    /// `extrusion_entities_append_paths_with_wipe()` groups rows in the order of the print, so a
    /// stroke between two of them parts them.
    pub(crate) fn connects_top_rows(&self, gap: &Gap) -> bool {
        let i = gap.before_deposit;
        let Some([a, b]) = i.checked_sub(1).and_then(|j| self.deposits.get(j..=i)) else {
            return false;
        };
        let [x, y, z] = gap.from;
        let [u, v, w] = gap.to;
        a.kind == MoveKind::Line(Fill::Top)
            && b.kind == a.kind
            && a.width_um == b.width_um
            && a.height_um == b.height_um
            && a.object == b.object
            && a.layer == b.layer
            && a.to == gap.from
            && z == w
            && b.to[2] == w
            && self.top_pass_before(i + 1).is_some_and(|start| start < i)
            && short_link([[x, y], [u, v]], a.width_um)
    }

    pub(crate) fn loop_ending_at(&self, end: usize) -> Option<usize> {
        let loops = match self.deposits.get(end.checked_sub(1)?)?.kind {
            MoveKind::Line(Fill::Brim | Fill::Gap | Fill::ThinWall) => &self.variable_loops,
            kind if kind.wall_depth().is_some() => &self.wall_loops,
            _ => return None,
        };
        let i = loops.binary_search_by_key(&end, |r| r.end).ok()?;
        Some(loops[i].start)
    }
}

impl crate::PlacedPaths {
    /// The segments of these strokes, in coordinates of the object and the order of the print.
    pub fn for_each_segment(
        &self,
        layer: LayerId,
        order: &[LocalPath],
        mut extrude: impl FnMut(Point, Point, MoveKind, i64),
    ) {
        let LayerId(layer) = layer;
        for &path in order {
            let (fill, index) = match path {
                LocalPath::Wall { index } => {
                    let wall = &self.walls[layer].loops[index];
                    for [a, b] in wall.segments() {
                        let (kind, width) = self.wall_beads[layer].strand(wall, [a, b]);
                        extrude(a, b, kind, width);
                    }
                    continue;
                }
                LocalPath::Line { fill, index } => (fill, index),
            };
            let mut line = |[a, b]: Segment, fill, width| extrude(a, b, MoveKind::Line(fill), width);
            match fill {
                Fill::Brim | Fill::Gap | Fill::ThinWall => {
                    let path = &self.gap_paths[layer].paths[index];
                    path.segments().for_each(|(segment, width)| line(segment, fill, width));
                }
                Fill::Solid | Fill::VerticalShell | Fill::FloatingShell => {
                    let path = &self.solid_paths[layer].paths[index];
                    for ((segment, width), &floating) in path.segments().zip(&path.floating) {
                        let role = if floating {
                            Fill::FloatingShell
                        } else if path.vertical {
                            Fill::VerticalShell
                        } else {
                            Fill::Solid
                        };
                        line(segment, role, width);
                    }
                }
                Fill::Top | Fill::Bottom => {
                    let skin = if fill == Fill::Top { &self.top_skin } else { &self.bottom_skin };
                    let (segments, width) = skin[layer].run(index);
                    segments.iter().for_each(|&segment| line(segment, fill, width));
                }
                Fill::InternalBridge | Fill::Bridge => {
                    let internal = fill == Fill::InternalBridge;
                    let bridges = if internal { &self.internal_bridges } else { &self.external_bridges };
                    let path = &bridges[layer].paths[index];
                    path.points.array_windows().for_each(|&segment| line(segment, fill, path.width_um));
                }
                Fill::Sparse => {
                    let lines = &self.infill[layer];
                    let chain = lines.chains[index].array_windows();
                    chain.for_each(|&segment| line(segment, fill, lines.width_um));
                }
            }
        }
    }
}

#[derive(Hash)]
pub(crate) struct PlaceDeposits;
impl Stage for PlaceDeposits {
    type Input = (Artifact<PlatePaths>, Artifact<Schedule>);
    type Output = DepositPlan;
    const NAME: &'static str = "Deposits";
    const VERSION: u32 = 13;
    fn settings(&self) -> String {
        "Ordered deposits and transfer endpoints in plate coordinates".into()
    }
    fn run(&self, (plate, schedule): &Self::Input) -> Result<DepositPlan> {
        let mut plan = DepositPlan::default();
        let mut gaps = Vec::new();
        for &Visit { slot, layer } in schedule.iter() {
            let part = &plate.objects[slot];
            let span = part.order.schedule().span_um(layer).unwrap();
            let z = span.end as i64;
            let [dx, dy] = part.offset_um();
            let world = |[x, y]: Point| [x + dx, y + dy, z];
            let mut last_top = None;
            for path in part.order[layer.0].iter() {
                let first = plan.deposits.len();
                let extrude = |a: Point, b: Point, kind, width_um| {
                    let m = Move {
                        to: world(b),
                        kind,
                        width_um,
                        height_um: (span.end - span.start) as u32,
                        object: part.id,
                        layer,
                    };
                    let start = world(a);
                    if start == m.to {
                        return;
                    }
                    plan.start.get_or_insert(start);
                    if let Some(prev) = plan.deposits.last()
                        && prev.to != start
                    {
                        gaps.push(Gap::new(plan.deposits.len(), prev.to, start));
                    }
                    plan.deposits.push(m);
                };
                part.for_each_segment(layer, std::slice::from_ref(path), extrude);
                let looped = match *path {
                    LocalPath::Wall { .. } => true,
                    LocalPath::Line { fill: Fill::Brim | Fill::Gap | Fill::ThinWall, index } => {
                        part.gap_paths[layer.0].paths[index].from_loop
                    }
                    LocalPath::Line { .. } => false,
                };
                if looped {
                    plan.record_loop(first);
                }
                let top = if plan.deposits.len() == first + 1 {
                    path.top_pass(&part.top_skin[layer.0])
                } else {
                    None
                };
                if let Some(pass) = top {
                    if last_top == Some(pass) {
                        plan.top_passes.last_mut().unwrap().end = first + 1;
                    } else {
                        plan.top_passes.push(first..first + 1);
                    }
                }
                last_top = top;
            }
        }
        for gap in &mut gaps {
            gap.top_link = plan.connects_top_rows(gap);
        }
        plan.gaps = Artifact::new(gaps);
        Ok(plan)
    }
    fn bytes(out: &DepositPlan) -> usize {
        out.deposits.capacity() * size_of::<Move>()
            + out.gaps.capacity() * size_of::<Gap>()
            + out.wall_loops.capacity() * size_of::<std::ops::Range<usize>>()
            + out.variable_loops.capacity() * size_of::<std::ops::Range<usize>>()
            + out.top_passes.capacity() * size_of::<std::ops::Range<usize>>()
    }
}

/// A transfer owns the whole transition. Its range addresses eventual XYZ
/// moves and excludes the destination deposit. Filament policy can inspect
/// the endpoints without traversing or reconstructing expanded moves.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Transfer {
    pub gap: Gap,
    pub lift_um: i64,
    pub moves: std::ops::Range<usize>,
    pub kind: crate::LiftKind,
    /// Leading legs retrace the preceding deposition, without adding material.
    pub wipe_count: usize,
    pub(crate) points: Vec<Position>,
}
impl Transfer {
    /// Forced lifts remain ordinary travel even between neighbouring rows.
    pub fn is_top_link(&self) -> bool {
        self.gap.top_link
            && self.kind == crate::LiftKind::Direct
            && self.wipe_count == 0
            && self.lift_um == 0
            && self.moves.len() == 1
            && self.points.as_slice() == [self.gap.to]
    }

    pub fn waypoints(&self) -> impl Iterator<Item = Position> + '_ {
        self.points.iter().copied()
    }
    pub fn wipe(&self) -> &[Position] {
        &self.points[..self.wipe_count]
    }
}
pub type TransferPlan = Vec<Transfer>;

#[derive(Hash)]
pub(crate) struct ExpandMotion;
impl Stage for ExpandMotion {
    type Input = (Artifact<DepositPlan>, Artifact<TransferPlan>);
    type Output = PrintPlan;
    const NAME: &'static str = "Travel";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Expand transfer routes into continuous XYZ motion".into()
    }
    fn run(&self, (deposits, transfers): &Self::Input) -> Result<PrintPlan> {
        let mut by_layer: Vec<crate::LayerRun> = Vec::new();
        let mut by_object: Vec<crate::LayerRun> = Vec::new();
        let mut plan = PrintPlan {
            start: deposits.start,
            ..Default::default()
        };
        let mut next = transfers.iter().peekable();
        let mut visit = None;
        for (index, &m) in deposits.deposits.iter().enumerate() {
            let first = plan.moves.len();
            if let Some(t) = next.next_if(|t| t.gap.before_deposit == index) {
                if t.moves.start != first || plan.moves.last().map(|m| m.to) != Some(t.gap.from) {
                    return Err("Transfer does not follow its source deposit".into());
                }
                for to in t.waypoints() {
                    plan.moves.push(Move {
                        to,
                        kind: MoveKind::Travel,
                        width_um: 0,
                        height_um: 0,
                        ..m
                    });
                    plan.travels += 1;
                }
                if plan.moves.len() != t.moves.end {
                    return Err("Transfer range differs from expanded route".into());
                }
            }
            plan.moves.push(m);
            let run = crate::LayerRun {
                layer: m.layer,
                object: None,
                moves: first..plan.moves.len(),
            };
            if visit == Some((m.object, m.layer)) {
                by_object.last_mut().unwrap().moves.end = run.moves.end;
            } else {
                by_object.push(crate::LayerRun { object: Some(m.object), ..run.clone() });
                visit = Some((m.object, m.layer));
            }
            if let Some(last) = by_layer.last_mut().filter(|l| l.layer == m.layer) {
                last.moves.end = run.moves.end;
            } else {
                by_layer.push(run);
            }
        }
        if next.next().is_some() {
            return Err("Transfer has no destination deposit".into());
        }
        plan.endpoints = Artifact::new(plan.start.zip(plan.moves.last().map(|m| m.to)));
        plan.by_layer = Artifact::new(RunIndex::new(by_layer));
        plan.by_object = Artifact::new(RunIndex::new(by_object));
        Ok(plan)
    }
    fn bytes(plan: &PrintPlan) -> usize {
        plan.moves.capacity() * size_of::<Move>()
            + (plan.by_layer.runs.capacity() + plan.by_object.runs.capacity())
                * (size_of::<crate::LayerRun>() + size_of::<bool>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_multipath_link_requires_same_pass_width_and_consecutive_top_rows() {
        let row = Move {
            to: [2000, 0, 200],
            kind: MoveKind::Line(Fill::Top),
            width_um: 420,
            height_um: 200,
            object: mesh::ObjectId(1),
            layer: LayerId(0),
        };
        let mut plan = DepositPlan {
            deposits: vec![
                row,
                Move {
                    to: [0, 1260, 200],
                    ..row
                },
            ],
            ..Default::default()
        };
        let gap = Gap {
            before_deposit: 1,
            from: row.to,
            to: [2000, 1260, 200],
            top_link: false,
        };
        plan.top_passes.push(0..2);
        assert!(plan.connects_top_rows(&gap));
        assert!(!plan.connects_top_rows(&Gap {
            to: [2001, 1260, 200],
            ..gap
        }));
        let original = plan.deposits[1];
        for other in [
            Move {
                kind: MoveKind::Line(Fill::Gap),
                ..original
            },
            Move {
                object: mesh::ObjectId(2),
                ..original
            },
            Move {
                layer: LayerId(1),
                ..original
            },
            Move {
                width_um: 500,
                ..original
            },
        ] {
            plan.deposits[1] = other;
            assert!(!plan.connects_top_rows(&gap));
        }
        plan.deposits[1] = original;
        plan.top_passes = vec![0..1, 1..2];
        assert!(!plan.connects_top_rows(&gap));
    }

    #[test]
    fn rows_connect_up_to_three_widths_away() {
        assert!(short_link([[0, 0], [756, 1008]], 420));
        assert!(!short_link([[0, 0], [756, 1009]], 420));
        assert!(!short_link([[0, 0], [0, 0]], 420));
    }
}
