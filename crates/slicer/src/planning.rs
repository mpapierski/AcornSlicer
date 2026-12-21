//! FDM motion planning. The local stage refers to immutable geometry by
//! index. Place deposits, plan transfers, then expand the agreed XYZ routes.
mod islands;
pub(crate) mod studio;
pub(crate) mod routes;
use crate::{InfillPaths, LayerId, PlatePaths, Point, Segment, WallPaths, WallStart};
use mesh::ObjectId;
use pipeline::{Artifact, Result, Stage};
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Planning {
    pub job: crate::JobSettings,
    pub acceleration: crate::AccelerationSettings,
    pub plane_side: mesh::PlaneSide,
    pub bridges: crate::BridgeSettings,
    /// Studio Classic offsets and variable-width residual paths.
    pub classic: Option<crate::ClassicSettings>,
    pub vertical_shell: crate::VerticalShell,
    pub detect_narrow_internal_solid_infill: bool,
    pub detect_floating_vertical_shell: bool,
    pub top_shell_thickness_um: u32,
    pub bottom_shell_thickness_um: u32,
    pub reduce_infill_retraction: bool,
    pub support_check: Option<crate::SupportSettings>,
    pub widths: LineWidths,
    pub bead_shape: crate::BeadShape,
    /// Percentage of the mean adjacent spacing, applied only when walls exist.
    pub infill_overlap_percent: u8,
    /// Inward correction on the bed contact layer. Zero disables it.
    pub elephant_foot_um: u32,
    pub wall_resolution: crate::WallResolution,
    pub seam: Seam,
    /// Spread overhang penalties along external walls when aligning seams.
    pub seam_placement_away_from_overhangs: bool,
    /// Resolved length to trim from the end of each wall. Zero keeps loops closed.
    pub seam_gap_um: u32,
    pub routing: Routing,
    pub sequence: Sequence,
    pub travel: Travel,
    pub hop: crate::HopSettings,
    pub wipe: crate::WipeSettings,
    pub machine: crate::MachineSettings,
    pub profile: crate::MachineProfile,
    pub gcode: crate::GcodeStyle,
}

/// Resolved physical widths in micrometres. A first-layer override
/// applies to all roles. The normal widths are keyed independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineWidths {
    /// Process line_width used by Auto lift. Role widths are already resolved
    /// at import, so changing this tolerance leaves deposited paths alone.
    pub base_um: u32,
    pub first_um: Option<u32>,
    pub outer_um: u32,
    pub inner_um: u32,
    pub solid_um: u32,
    pub sparse_um: u32,
}
impl Default for LineWidths {
    fn default() -> Self {
        let width = crate::LINE_WIDTH_UM as u32;
        Self {
            base_um: width,
            first_um: None,
            outer_um: width,
            inner_um: width,
            solid_um: width,
            sparse_um: width,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Seam {
    #[default]
    Rear,
    Front,
    Aligned,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sequence {
    #[default]
    ByLayer,
    ByObject,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Travel {
    /// Follow the profile. Transfers without an active hop or wipe are direct.
    #[default]
    Direct,
    /// Diagnostic override. Lift every XY gap by 0.4 mm, with no wipe.
    Lift,
}
pub const LIFT_UM: i64 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fill {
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

/// One continuous path. Walls always follow their original winding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalPath {
    Wall {
        index: usize,
        /// First directed source edge. See PlacedPaths::wall_starts for the exact endpoints.
        seam: usize,
    },
    /// Sparse, solid, gap and thin wall indices address whole polylines.
    Line {
        fill: Fill,
        index: usize,
        reverse: bool,
    },
}

pub type LocalOrder = Vec<LocalPath>;

/// Geometry shared by routing, layer contact checks and wall speed bands.
/// Floating speed boundaries are annotations applied after these consumers.
#[derive(Clone, Hash)]
pub(crate) struct LayerPaths {
    pub walls: Artifact<WallPaths>,
    /// Only contact checks need this projection, and only if a split or gap
    /// changed the deposited pieces. Pure rotations share the original audit.
    pub wall_cuts: Option<Artifact<Vec<WallStart>>>,
    pub gaps: Artifact<crate::GapPaths>,
    pub sparse: Artifact<crate::ConnectedInfill>,
    pub top: Artifact<InfillPaths>,
    pub bottom: Artifact<InfillPaths>,
    pub solids: Artifact<crate::SolidPaths>,
    pub internal: Artifact<crate::BridgeLines>,
    pub external: Artifact<crate::BridgeLines>,
}

impl LayerPaths {
    fn line_ends(&self, fill: Fill, index: usize, reverse: bool) -> Segment {
        let LayerPaths {
            sparse,
            top,
            bottom,
            solids,
            internal,
            external,
            ..
        } = self;
        let [a, b] = match fill {
            Fill::Gap | Fill::ThinWall => {
                let p = &self.gaps.paths[index].points;
                [p[0], *p.last().unwrap()]
            }
            Fill::InternalBridge | Fill::Bridge => {
                let lines = if fill == Fill::Bridge { external } else { internal };
                let p = &lines.paths[index].points;
                [p[0], *p.last().unwrap()]
            }
            Fill::Top => top.segments[index],
            Fill::Bottom => bottom.segments[index],
            Fill::Solid => {
                let p = &solids.paths[index].points;
                [p[0], *p.last().unwrap()]
            }
            Fill::VerticalShell | Fill::FloatingShell => {
                unreachable!("shell rates are assigned per edge")
            }
            Fill::Sparse => sparse.ends(index),
        };
        if reverse { [b, a] } else { [a, b] }
    }

    /// Project the selected order to the directed, pre-wipe fill gaps. A
    /// wall terminates the run. Never join across one or split a chain.
    pub(crate) fn fill_gaps(&self, order: &LocalOrder) -> Vec<Segment> {
        let mut gaps = Vec::new();
        let mut previous = None;
        for &path in order {
            let LocalPath::Line {
                fill,
                index,
                reverse,
            } = path
            else {
                previous = None;
                continue;
            };
            if fill == Fill::ThinWall {
                previous = None;
                continue;
            }
            let [start, end] = self.line_ends(fill, index, reverse);
            if let Some(from) = previous
                && from != start
            {
                gaps.push([from, start]);
            }
            previous = Some(end);
        }
        gaps
    }
}

/// Both policies keep wall seams and whole chains. Shorter also selects
/// among local alternatives in scheduled plate order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Routing {
    Scanlines,
    #[default]
    Shorter,
}

#[derive(Hash)]
pub(crate) struct OrderPaths {
    pub routing: Routing,
}

impl Stage for OrderPaths {
    type Input = (
        Artifact<LayerPaths>,
        Artifact<(Artifact<crate::WallNesting>, Artifact<Vec<WallStart>>)>,
    );
    type Output = LocalOrder;
    const NAME: &'static str = "Order paths";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        let policy = match self.routing {
            Routing::Scanlines => "alternating scanlines",
            Routing::Shorter => "directed nested walls · island infill · open solids by pass",
        };
        format!("Inner walls first · {policy}")
    }
    fn run(&self, (input, layout): &Self::Input) -> Result<LocalOrder> {
        let (nesting, starts) = &**layout;
        let LayerPaths {
            walls,
            sparse,
            top,
            bottom,
            solids,
            internal,
            external,
            ..
        } = &**input;
        let mut order = Vec::new();
        let mut indices: Vec<_> = (0..walls.loops.len()).collect();
        indices.sort_by_key(|&i| Reverse(walls.loops[i].depth));
        for index in indices {
            order.push(LocalPath::Wall {
                index,
                seam: starts[index].edge,
            });
        }
        for (index, path) in input.gaps.paths.iter().enumerate() {
            order.push(LocalPath::Line {
                fill: path.fill(),
                index,
                reverse: false,
            });
        }
        // Clipping around holes can split a scanline. Reverse the order of
        // its fragments as well as their directions on every other row.
        for (fill, lines) in [(Fill::Bridge, external), (Fill::InternalBridge, internal)] {
            scanlines(&mut order, fill, &lines.paths, |p| [p.points[0], p.points[1]]);
        }
        for (fill, lines) in [(Fill::Bottom, bottom), (Fill::Top, top)] {
            scanlines(&mut order, fill, &lines.segments, |s| *s);
        }
        for index in 0..solids.paths.len() {
            order.push(LocalPath::Line {
                fill: Fill::Solid,
                index,
                reverse: false,
            });
        }
        scanlines(&mut order, Fill::Sparse, &sparse.chains, |path| {
            [path[0], path[1]]
        });
        if self.routing == Routing::Shorter {
            shorten(&mut order, input, nesting, starts);
        }
        Ok(order)
    }
    fn bytes(order: &LocalOrder) -> usize {
        order.capacity() * size_of::<LocalPath>()
    }
}

fn scanlines<T>(
    order: &mut LocalOrder,
    fill: Fill,
    paths: &[T],
    first_edge: impl Fn(&T) -> crate::Segment,
) {
    let mut first = 0;
    let mut reverse = false;
    for row in paths.chunk_by(|a, b| {
        let (a, b) = (first_edge(a), first_edge(b));
        // Use perpendicular distance for diagonal bridge rows too.
        // Clipping rounds endpoints to the micrometre grid.
        let dx = a[1][0] - a[0][0];
        let dy = a[1][1] - a[0][1];
        let cross = i128::from(dx) * i128::from(b[0][1] - a[0][1])
            - i128::from(dy) * i128::from(b[0][0] - a[0][0]);
        cross.abs() <= 2 * i128::from(dx.abs() + dy.abs())
    }) {
        for j in 0..row.len() {
            let index = first + if reverse { row.len() - 1 - j } else { j };
            order.push(LocalPath::Line {
                fill,
                index,
                reverse,
            });
        }
        reverse = !reverse;
        first += row.len();
    }
}

/// Wall endpoints are directed, even if a seam gap separates them.
/// An open fill line can be printed in either direction.
#[derive(Clone, Copy)]
struct Candidate {
    path: LocalPath,
    start: Point,
    end: Point,
}

impl Candidate {
    fn new(path: LocalPath, input: &LayerPaths, starts: &[WallStart]) -> Self {
        let [start, end] = match path {
            LocalPath::Wall { index, .. } => [starts[index].entry, starts[index].exit],
            LocalPath::Line {
                fill,
                index,
                reverse,
            } => input.line_ends(fill, index, reverse),
        };
        Self { path, start, end }
    }
    fn solid_index(&self) -> Option<usize> {
        match self.path {
            LocalPath::Line {
                fill: Fill::Solid,
                index,
                ..
            } => Some(index),
            _ => None,
        }
    }

    fn reverse(&mut self) {
        if let LocalPath::Line { reverse, .. } = &mut self.path {
            *reverse = !*reverse;
            std::mem::swap(&mut self.start, &mut self.end);
        }
    }
}

fn squared(a: Point, b: Point) -> i128 {
    let x = i128::from(a[0]) - i128::from(b[0]);
    let y = i128::from(a[1]) - i128::from(b[1]);
    x * x + y * y
}

fn travel_length(paths: &[Candidate]) -> f64 {
    paths
        .windows(2)
        .map(|p| (squared(p[0].end, p[1].start) as f64).sqrt())
        .sum()
}

// Bound the search on large layers. Equal distances keep the earlier
// candidate, and ties between endpoints retain orientation.
fn nearest(paths: &mut [Candidate], mut at: Point) {
    for batch in paths.chunks_mut(256) {
        for i in 0..batch.len() {
            let mut best = (i128::MAX, i, false);
            for (j, p) in batch.iter().enumerate().skip(i) {
                let forward = squared(at, p.start);
                let back = match p.path {
                    LocalPath::Line { .. } => squared(at, p.end),
                    LocalPath::Wall { .. } => forward,
                };
                best = best.min((forward.min(back), j, back < forward));
            }
            batch.swap(i, best.1);
            if best.2 {
                batch[i].reverse();
            }
            at = batch[i].end;
        }
    }
}

fn shorten(
    order: &mut [LocalPath],
    input: &LayerPaths,
    nesting: &crate::WallNesting,
    starts: &[WallStart],
) {
    // Preserve both visit endpoints, including orientation. This makes the
    // comparison independent of placement, adjacent layers and print order.
    if order.len() < 3 {
        return;
    }
    let mut paths: Vec<_> = order
        .iter()
        .map(|&p| Candidate::new(p, input, starts))
        .collect();
    let before = travel_length(&paths);
    let mut at = paths[0].end;
    let walls = &input.walls.loops;
    let last = paths.len() - 1;
    for group in paths[1..last].chunk_by_mut(|a, b| same_role(a.path, b.path, walls)) {
        if group[0].solid_index().is_none() {
            nearest(group, at);
        }
        at = group.last().unwrap().end;
    }
    // Start the refinement from whichever of the two orders won.
    if before - travel_length(&paths) <= 1e-6 {
        for (c, &original) in paths.iter_mut().zip(order.iter()) {
            *c = Candidate::new(original, input, starts);
        }
    }
    untangle(&mut paths, |a, b| {
        a.solid_index().is_none() && same_role(a.path, b.path, walls)
    });
    shorten_solids(&mut paths, &input.solids);
    islands::improve(&mut paths, input, nesting);
    if before - travel_length(&paths) > 1e-6 {
        for (original, p) in order.iter_mut().zip(paths) {
            *original = p.path;
        }
    }
}

// Adapted from Bambu Studio v02.09.02.62, FillFloatingConcentric.cpp
// (toplogic_sort_extruisons). Studio chooses the nearest available path
// subject to inset dependencies. Our offset kernel emits those passes in
// order, so only open fragments of the current pass are available. A loop
// stays fixed even though seam clipping left distinct endpoints.
fn shorten_solids(paths: &mut [Candidate], solids: &crate::SolidPaths) {
    if solids.paths.is_empty() {
        return;
    }
    let pass = |p: &Candidate| {
        let s = &solids.paths[p.solid_index()?];
        (!s.from_loop).then_some(s.pass)
    };
    let mut trial = Vec::new();
    let last = paths.len() - 1;
    let mut first = 1;
    while first < last {
        let Some(id) = pass(&paths[first]) else {
            first += 1;
            continue;
        };
        let mut end = first + 1;
        while end < last && pass(&paths[end]) == Some(id) {
            end += 1;
        }
        // Include both links to the already routed neighbours. A cheaper
        // interior is no win if its new exit costs more than it saves.
        shorten_run(&mut paths[first - 1..=end], &mut trial);
        first = end;
    }
}

// A reversible run and its two fixed neighbours.
fn shorten_run(span: &mut [Candidate], trial: &mut Vec<Candidate>) {
    let last = span.len() - 1;
    let mut best = travel_length(span);
    for from_exit in [false, true] {
        trial.clear();
        trial.extend_from_slice(span);
        let run = &mut trial[1..last];
        if from_exit {
            reverse_run(run);
            nearest(run, span[last].start);
            reverse_run(run);
        } else {
            nearest(run, span[0].end);
        }
        let cost = travel_length(trial);
        if best - cost > 1e-6 {
            span.copy_from_slice(trial);
            best = cost;
        }
    }
    untangle(span, |_, _| true);
}

fn reverse_run(run: &mut [Candidate]) {
    run.reverse();
    for path in run {
        path.reverse();
    }
}

fn same_role(a: LocalPath, b: LocalPath, walls: &[crate::Wall]) -> bool {
    match (a, b) {
        (LocalPath::Wall { index: i, .. }, LocalPath::Wall { index: j, .. }) => {
            walls[i].depth == walls[j].depth
        }
        (LocalPath::Line { fill: i, .. }, LocalPath::Line { fill: j, .. }) => i == j,
        _ => false,
    }
}

// Reversing a run and flipping each open path swaps its entrance and
// exit. All internal travel distances are unchanged. Only two links
// need to be priced, even when the run contains many scanline fragments.
fn untangle(paths: &mut [Candidate], same_group: impl Fn(&Candidate, &Candidate) -> bool) {
    let length = |p, q| (squared(p, q) as f64).sqrt();
    let last = paths.len() - 1;
    for _ in 0..4 {
        let mut improved = false;
        for i in 1..last {
            let from = paths[i - 1].end;
            let enter = length(from, paths[i].start);
            let mut best = 1e-6;
            let mut stop = None;
            // Keep each visit's endpoints fixed. Never move a line past
            // another feature, or a wall past a different perimeter depth.
            for j in i..last.min(i + 128) {
                // A gapped wall cannot flip. The two-link identity no
                // longer holds for a reversal that includes one.
                if (matches!(paths[j].path, LocalPath::Wall { .. }) && paths[j].start != paths[j].end)
                    || !same_group(&paths[i], &paths[j])
                {
                    break;
                }
                let to = paths[j + 1].start;
                let exit = length(paths[j].end, to);
                let a = length(from, paths[j].end);
                let b = length(paths[i].start, to);
                // Neither sorted connection may lengthen. The number of
                // links above *any* retraction threshold cannot increase.
                if a.min(b) > enter.min(exit) || a.max(b) > enter.max(exit) {
                    continue;
                }
                let saved = enter + exit - a - b;
                if saved > best {
                    stop = Some(j);
                    best = saved;
                }
            }
            if let Some(j) = stop {
                reverse_run(&mut paths[i..=j]);
                improved = true;
            }
        }
        if !improved {
            break;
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

impl Sequence {
    fn key(self, visit: Visit) -> (usize, usize) {
        match self {
            Self::ByLayer => (visit.layer.0, visit.slot),
            Self::ByObject => (visit.slot, visit.layer.0),
        }
    }

    /// Find a visit without scanning the entire schedule on every frame.
    pub fn index_of(self, schedule: &[Visit], visit: Visit) -> Option<usize> {
        schedule
            .binary_search_by_key(&self.key(visit), |&v| self.key(v))
            .ok()
    }
}

impl Stage for Sequence {
    type Input = Schedule;
    type Output = Schedule;
    const NAME: &'static str = "Schedule";
    fn settings(&self) -> String {
        match self {
            Self::ByLayer => "By layer · plate order at each height",
            Self::ByObject => "By object · finish each in plate order",
        }
        .into()
    }
    fn run(&self, visits: &Schedule) -> Result<Schedule> {
        // The visit projection is object-major with ascending layers.
        let mut order = visits.clone();
        if *self == Self::ByLayer {
            order.sort_unstable_by_key(|&v| self.key(v));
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
    Wall { depth: u8 },
    Line(Fill),
}

impl MoveKind {
    pub fn is_wall(self) -> bool {
        matches!(self, Self::Wall { .. } | Self::Line(Fill::ThinWall))
    }
    pub fn is_fill(self) -> bool {
        matches!(self, Self::Line(fill) if fill != Fill::ThinWall)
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
    fn new(runs: Vec<crate::LayerRun>) -> Artifact<Self> {
        let initial = Artifact::new(runs.iter().map(|run| run.layer.0 == 0).collect());
        Artifact::new(Self {
            runs: Artifact::new(runs),
            initial,
        })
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
    /// Only consecutive fill paths of one object on one layer can use a local exception.
    pub fill_pair: Option<(ObjectId, LayerId)>,
}

#[derive(Default, Hash)]
pub struct DepositPlan {
    pub start: Option<Position>,
    pub deposits: Vec<Move>,
    pub gaps: Artifact<Vec<Gap>>,
}

impl crate::PlacedPaths {
    /// Resolve a candidate from this object's layer in local coordinates.
    /// The inspector and deposition stage walk exactly the same directed
    /// pieces, including seam cuts and per-edge solid roles.
    pub fn for_each_segment(
        &self,
        layer: LayerId,
        order: &[LocalPath],
        mut extrude: impl FnMut(Point, Point, MoveKind, i64),
    ) {
        for &path in order {
            match path {
                LocalPath::Wall { index, .. } => {
                    let wall = &self.walls[layer.0].loops[index];
                    let start = self.wall_starts[layer.0][index];
                    for [a, b] in start.pieces(wall) {
                        extrude(a, b, MoveKind::Wall { depth: wall.depth }, wall.width_um);
                    }
                }
                LocalPath::Line {
                    fill: fill @ (Fill::Gap | Fill::ThinWall),
                    index,
                    reverse,
                } => {
                    let path = &self.gap_paths[layer.0].paths[index];
                    if reverse {
                        for ([a, b], w) in path.segments().rev() {
                            extrude(b, a, MoveKind::Line(fill), w);
                        }
                    } else {
                        for ([a, b], w) in path.segments() {
                            extrude(a, b, MoveKind::Line(fill), w);
                        }
                    }
                }
                LocalPath::Line {
                    fill: Fill::Solid,
                    index,
                    reverse,
                } => {
                    let path = &self.solid_paths[layer.0].paths[index];
                    let n = path.points.len() - 1;
                    for step in 0..n {
                        let i = if reverse { n - step - 1 } else { step };
                        let (a, b) = (path.points[i], path.points[i + 1]);
                        let role = if path.floating[i] {
                            Fill::FloatingShell
                        } else if path.vertical {
                            Fill::VerticalShell
                        } else {
                            Fill::Solid
                        };
                        let (a, b) = if reverse { (b, a) } else { (a, b) };
                        extrude(a, b, MoveKind::Line(role), path.width_um);
                    }
                }
                LocalPath::Line {
                    fill,
                    index,
                    reverse,
                } => {
                    let (path, width) = match fill {
                        Fill::VerticalShell | Fill::FloatingShell | Fill::Solid => {
                            unreachable!("solid paths handled separately")
                        }
                        Fill::Gap | Fill::ThinWall => {
                            unreachable!("variable paths handled separately")
                        }
                        Fill::Bottom => self.bottom_skin[layer.0].stroke(index),
                        Fill::InternalBridge => self.internal_bridges[layer.0].stroke(index),
                        Fill::Bridge => self.external_bridges[layer.0].stroke(index),
                        Fill::Top => self.top_skin[layer.0].stroke(index),
                        Fill::Sparse => {
                            let paths = &self.connected_infill[layer.0];
                            (paths.chains[index].as_slice(), paths.width_um)
                        }
                    };
                    if reverse {
                        for &[a, b] in path.array_windows().rev() {
                            extrude(b, a, MoveKind::Line(fill), width);
                        }
                    } else {
                        for &[a, b] in path.array_windows() {
                            extrude(a, b, MoveKind::Line(fill), width);
                        }
                    }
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
    const VERSION: u32 = 3;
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
            let [dx, dy] = part.offset().map(|mm| (mm as f64 * 1000.).round() as i64);
            let world = |[x, y]: Point| [x + dx, y + dy, z];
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
                    let fill_pair = (prev.kind.is_fill()
                        && m.kind.is_fill()
                        && prev.object == m.object
                        && prev.layer == layer
                        && prev.to[2] == start[2])
                        .then_some((m.object, layer));
                    gaps.push(Gap {
                        before_deposit: plan.deposits.len(),
                        from: prev.to,
                        to: start,
                        fill_pair,
                    });
                }
                plan.deposits.push(m);
            };
            part.for_each_segment(layer, &part.order[layer.0], extrude);
        }
        plan.gaps = Artifact::new(gaps);
        Ok(plan)
    }
    fn bytes(out: &DepositPlan) -> usize {
        out.deposits.capacity() * size_of::<Move>() + out.gaps.capacity() * size_of::<Gap>()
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
    pub fn waypoints(&self) -> impl Iterator<Item = Position> + '_ {
        self.points.iter().copied()
    }
    pub fn wipe(&self) -> &[Position] {
        &self.points[..self.wipe_count]
    }
}
pub type TransferPlan = Vec<Transfer>;

impl Stage for Travel {
    type Input = Vec<Gap>;
    type Output = TransferPlan;
    const NAME: &'static str = "Transfers";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        match self {
            Self::Direct => "Direct · Z up before XY, Z down after".into(),
            Self::Lift => format!("Lift {:.2} mm for XY travel", LIFT_UM as f64 / 1000.),
        }
    }
    fn run(&self, gaps: &Vec<Gap>) -> Result<TransferPlan> {
        crate::transfer::plain(gaps, *self)
    }
    fn bytes(out: &TransferPlan) -> usize {
        out.capacity() * size_of::<Transfer>()
            + out
                .iter()
                .map(|t| t.points.capacity() * size_of::<Position>())
                .sum::<usize>()
    }
}

#[derive(Hash)]
pub(crate) struct ExpandMotion;
impl Stage for ExpandMotion {
    type Input = (Artifact<DepositPlan>, Artifact<TransferPlan>);
    type Output = PrintPlan;
    const NAME: &'static str = "Travel";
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
                moves: first..plan.moves.len(),
            };
            if visit == Some((m.object, m.layer)) {
                by_object.last_mut().unwrap().moves.end = run.moves.end;
            } else {
                by_object.push(run.clone());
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
        plan.by_layer = RunIndex::new(by_layer);
        plan.by_object = RunIndex::new(by_object);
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
    fn a_wall_exit_is_neither_a_possible_entry_nor_a_reversible_path() {
        let wall = |index, start, end| Candidate {
            path: LocalPath::Wall { index, seam: 0 },
            start: [start, 0],
            end: [end, 0],
        };
        let mut run = [wall(0, 100, 1), wall(1, 20, 70), wall(2, 68, 0)];
        nearest(&mut run, [0, 0]);
        assert_eq!(run.map(|w| w.start[0]), [20, 68, 100]);
        // Pricing a reversal from the back would choose a free entrance
        // and exit here. The actual forward entries make that move worse.
        let mut paths = [
            wall(0, 0, 0),
            wall(1, 90, 100),
            wall(2, 100, 0),
            wall(3, 90, 90),
        ];
        let original = paths;
        untangle(&mut paths, |_, _| true);
        assert_eq!(paths.map(|p| p.path), original.map(|p| p.path));
    }

    #[test]
    fn open_shell_fragments_stay_in_their_pass_and_leave_seams_fixed() {
        let mut solids = crate::SolidPaths::default();
        let mut paths = Vec::new();
        let mut add = |pass, from_loop, start, end| {
            let index = solids.paths.len();
            solids.paths.push(crate::SolidPath {
                points: vec![start, end],
                width_um: 420,
                pass,
                vertical: true,
                from_loop,
                floating: vec![false],
            });
            paths.push(Candidate {
                path: LocalPath::Line {
                    fill: Fill::Solid,
                    index,
                    reverse: false,
                },
                start,
                end,
            });
        };
        // A thin U gives two short clips per row, initially alternating
        // between opposite sides of the hull. The visit endpoints are open.
        for y in (0..20_000).step_by(400) {
            for x in [0, 40_000] {
                add(0, false, [x, y], [x + 400, y]);
            }
        }
        // A 60 µm seam gap must not turn a closed offset into a free path.
        add(100, true, [8000, 5000], [8060, 5000]);
        for pass in [101, 105] {
            for x in [0, 40_000, 400, 40_400] {
                add(pass, false, [x, 0], [x, 400]);
            }
        }
        let original = paths.clone();
        shorten_solids(&mut paths, &solids);
        assert!(travel_length(&paths[..100]) < travel_length(&original[..100]) / 20.);
        for i in [0, 100, paths.len() - 1] {
            assert_eq!(paths[i].path, original[i].path);
        }
        let mut indices = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            let index = p.solid_index().unwrap();
            assert_eq!(solids.paths[index].pass, solids.paths[i].pass);
            indices.push(index);
        }
        indices.sort_unstable();
        assert!(indices.into_iter().eq(0..paths.len()));
        assert!(
            paths
                .iter()
                .any(|p| matches!(p.path, LocalPath::Line { reverse: true, .. }))
        );
    }

    #[test]
    fn a_nearer_solid_entry_cannot_buy_a_longer_overall_route() {
        let solids = crate::SolidPaths {
            paths: vec![crate::SolidPath {
                points: vec![[100, 0], [0, 0]],
                width_um: 420,
                pass: 0,
                vertical: false,
                from_loop: false,
                floating: vec![false],
            }],
            ..Default::default()
        };
        let anchor = |x| Candidate {
            path: LocalPath::Wall { index: 0, seam: 0 },
            start: [x, 0],
            end: [x, 0],
        };
        let stroke = Candidate {
            path: LocalPath::Line {
                fill: Fill::Solid,
                index: 0,
                reverse: false,
            },
            start: [100, 0],
            end: [0, 0],
        };
        let mut paths = [anchor(40), stroke, anchor(0)];
        shorten_solids(&mut paths, &solids);
        assert_eq!(paths[1].path, stroke.path);
    }

    #[test]
    fn refine_crossing_lines_preserves_each_role_and_all_retraction_thresholds() {
        let path = |index, x, y, u, v| Candidate {
            path: LocalPath::Line {
                fill: Fill::Top,
                index,
                reverse: false,
            },
            start: [x, y],
            end: [u, v],
        };
        let original = [
            path(0, -100, 0, 0, 0),
            path(1, 5000, 5000, 5100, 5000),
            path(2, 100, 5000, 0, 5000),
            path(3, 5000, 0, 5100, 0),
        ];
        let mut routed = original;
        untangle(&mut routed, |a, b| same_role(a.path, b.path, &[]));
        assert!(travel_length(&routed) < travel_length(&original));
        assert_eq!(routed[0].path, original[0].path);
        assert_eq!(routed[3].path, original[3].path);
        let distances = |v: &[Candidate]| {
            let mut d: Vec<_> = v.windows(2).map(|p| squared(p[0].end, p[1].start)).collect();
            d.sort_unstable();
            d
        };
        assert!(
            distances(&routed)
                .iter()
                .zip(distances(&original))
                .all(|(&a, b)| a <= b)
        );
        let mut mixed = original;
        mixed[2].path = LocalPath::Line {
            fill: Fill::Sparse,
            index: 0,
            reverse: false,
        };
        untangle(&mut mixed, |a, b| same_role(a.path, b.path, &[]));
        assert!(matches!(mixed[1].path, LocalPath::Line { fill: Fill::Top, .. }));
        assert!(matches!(
            mixed[2].path,
            LocalPath::Line {
                fill: Fill::Sparse,
                ..
            }
        ));
    }
}
