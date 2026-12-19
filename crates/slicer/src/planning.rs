//! FDM motion planning. The local stage refers to immutable geometry by
//! index. Only the final stage resolves placement and connects visits.
use crate::{InfillPaths, LayerId, PlatePaths, Point, WallPaths};
use mesh::ObjectId;
use pipeline::{Artifact, Result, Stage};
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Planning {
    pub job: crate::JobSettings,
    pub acceleration: crate::AccelerationSettings,
    pub plane_side: mesh::PlaneSide,
    pub bridges: crate::BridgeSettings,
    pub vertical_shell: bool,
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
    pub routing: Routing,
    pub sequence: Sequence,
    pub travel: Travel,
    pub machine: crate::MachineSettings,
    pub profile: crate::MachineProfile,
    pub gcode: crate::GcodeStyle,
}

/// Resolved physical widths in micrometres. A first-layer override
/// applies to all roles. The normal widths are keyed independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineWidths {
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sequence {
    #[default]
    ByLayer,
    ByObject,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Travel {
    #[default]
    Direct,
    Lift,
}
pub const LIFT_UM: i64 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fill {
    InternalBridge,
    Bridge,
    Bottom,
    Top,
    Sparse,
}

/// One continuous path. Wall winding is preserved, including the closing edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalPath {
    Wall { index: usize, seam: usize },
    Line { fill: Fill, index: usize, reverse: bool },
}

pub type LocalOrder = Vec<LocalPath>;

type LinePair = Artifact<(Artifact<InfillPaths>, Artifact<InfillPaths>)>;
pub(crate) type LayerPaths = (
    Artifact<(Artifact<WallPaths>, Artifact<InfillPaths>)>,
    Artifact<(LinePair, LinePair)>,
);

/// Object-local path order. Both policies keep wall depth, seam and fill roles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Routing {
    Scanlines,
    #[default]
    Shorter,
}

#[derive(Hash)]
pub(crate) struct OrderPaths {
    pub seam: Seam,
    pub routing: Routing,
}

impl Stage for OrderPaths {
    type Input = LayerPaths;
    type Output = LocalOrder;
    const NAME: &'static str = "Order paths";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let policy = match self.routing {
            Routing::Scanlines => "alternating scanlines",
            Routing::Shorter => "nearest paths and shorter connections",
        };
        format!("{:?} seam · inner walls first · {policy}", self.seam)
    }
    fn run(&self, input: &LayerPaths) -> Result<LocalOrder> {
        let (walls, sparse) = &*input.0;
        let (top, bottom) = &*input.1.0;
        let (internal, external) = &*input.1.1;
        let mut order = Vec::new();
        let mut indices: Vec<_> = (0..walls.loops.len()).collect();
        indices.sort_by_key(|&i| Reverse(walls.loops[i].depth));
        for index in indices {
            let ring = &walls.loops[index].points;
            let seam = (0..ring.len())
                .min_by_key(|&i| {
                    let [x, y] = ring[i];
                    (if self.seam == Seam::Rear { -y } else { y }, x)
                })
                .ok_or("Empty wall loop")?;
            order.push(LocalPath::Wall { index, seam });
        }
        // Clipping around holes can split a scanline. Reverse the order of
        // its fragments as well as their directions on every other row.
        for (fill, lines) in [
            (Fill::Bridge, external),
            (Fill::InternalBridge, internal),
            (Fill::Bottom, bottom),
            (Fill::Top, top),
            (Fill::Sparse, sparse),
        ] {
            let mut first = 0;
            let mut reverse = false;
            for row in lines.segments.chunk_by(|a, b| {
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
                    order.push(LocalPath::Line { fill, index, reverse });
                }
                reverse = !reverse;
                first += row.len();
            }
        }
        if self.routing == Routing::Shorter {
            shorten(&mut order, input);
        }
        Ok(order)
    }
    fn bytes(order: &LocalOrder) -> usize {
        order.capacity() * size_of::<LocalPath>()
    }
}

/// A closed wall always starts and ends at its seam. An open fill line can
/// be printed in either direction without changing its deposited geometry.
#[derive(Clone, Copy)]
struct Candidate {
    path: LocalPath,
    start: Point,
    end: Point,
}

impl Candidate {
    fn new(path: LocalPath, input: &LayerPaths) -> Self {
        let (walls, sparse) = &*input.0;
        let (top, bottom) = &*input.1.0;
        let (internal, external) = &*input.1.1;
        let [start, end] = match path {
            LocalPath::Wall { index, seam } => [walls.loops[index].points[seam]; 2],
            LocalPath::Line { fill, index, reverse } => {
                let paths = match fill {
                    Fill::InternalBridge => internal,
                    Fill::Bridge => external,
                    Fill::Top => top,
                    Fill::Bottom => bottom,
                    Fill::Sparse => sparse,
                };
                let [a, b] = paths.segments[index];
                if reverse { [b, a] } else { [a, b] }
            }
        };
        Self { path, start, end }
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

fn shorten(order: &mut [LocalPath], input: &LayerPaths) {
    // Preserve both visit endpoints, including orientation. This makes the
    // comparison independent of placement, adjacent layers and print order.
    if order.len() < 3 {
        return;
    }
    let mut paths: Vec<_> = order.iter().map(|&p| Candidate::new(p, input)).collect();
    let before = travel_length(&paths);
    let mut at = paths[0].end;
    let walls = &input.0.0.loops;
    let last = paths.len() - 1;
    for group in paths[1..last].chunk_by_mut(|a, b| same_role(a.path, b.path, walls)) {
        // Bound the search on large solid layers. Equal distances keep the
        // earlier candidate, and ties between endpoints retain orientation.
        for batch in group.chunks_mut(256) {
            for i in 0..batch.len() {
                let mut best = (i128::MAX, i, false);
                for (j, p) in batch.iter().enumerate().skip(i) {
                    let forward = squared(at, p.start);
                    let back = squared(at, p.end);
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
    // Start the refinement from whichever of the two orders won.
    if before - travel_length(&paths) <= 1e-6 {
        for (c, &original) in paths.iter_mut().zip(order.iter()) {
            *c = Candidate::new(original, input);
        }
    }
    untangle(&mut paths, walls);
    if before - travel_length(&paths) > 1e-6 {
        for (original, p) in order.iter_mut().zip(paths) {
            *original = p.path;
        }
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
fn untangle(paths: &mut [Candidate], walls: &[crate::Wall]) {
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
                if !same_role(paths[i].path, paths[j].path, walls) {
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
                let run = &mut paths[i..=j];
                run.reverse();
                for path in run {
                    path.reverse();
                }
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
        // Assembly produces object-major order with ascending layers.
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

    fn extrude(&mut self, from: Position, extrusion: Move, travel: Travel) {
        if from == extrusion.to {
            return;
        }
        let previous = self.moves.last().map_or(from, |m| m.to);
        self.start.get_or_insert(from);
        if previous != from {
            let mut last = previous;
            let mut connect = |to| {
                if last != to {
                    self.moves.push(Move {
                        to,
                        kind: MoveKind::Travel,
                        width_um: 0,
                        height_um: 0,
                        ..extrusion
                    });
                    self.travels += 1;
                    last = to;
                }
            };
            // Across objects we may descend. Move horizontally at the
            // higher endpoint (plus any lift) before dropping to the next start.
            if previous[..2] != from[..2] {
                let lift = if travel == Travel::Lift { LIFT_UM } else { 0 };
                let z = previous[2].max(from[2]) + lift;
                connect([previous[0], previous[1], z]);
                connect([from[0], from[1], z]);
            }
            connect(from);
        }
        self.moves.push(extrusion);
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

impl Stage for Travel {
    type Input = (Artifact<PlatePaths>, Artifact<Schedule>);
    type Output = PrintPlan;
    const NAME: &'static str = "Travel";
    fn settings(&self) -> String {
        match self {
            Self::Direct => "Direct · Z up before XY, Z down after".into(),
            Self::Lift => format!("Lift {:.2} mm for XY travel", LIFT_UM as f64 / 1000.),
        }
    }
    fn run(&self, (plate, schedule): &Self::Input) -> Result<PrintPlan> {
        let mut plan = PrintPlan::default();
        let mut by_layer: Vec<crate::LayerRun> = vec![];
        let mut by_object = vec![];
        for &Visit { slot, layer } in schedule.iter() {
            let first_move = plan.moves.len();
            let part = &plate.objects[slot];
            let span = part.order.schedule().span_um(layer).unwrap();
            let z = span.end as i64;
            let [dx, dy] = part.offset().map(|mm| (mm as f64 * 1000.).round() as i64);
            let world = |[x, y]: Point| [x + dx, y + dy, z];
            let mut extrude = |a: Point, b: Point, kind, width_um| {
                let m = Move {
                    to: world(b),
                    kind,
                    width_um,
                    height_um: (span.end - span.start) as u32,
                    object: part.id,
                    layer,
                };
                plan.extrude(world(a), m, *self);
            };
            for &path in part.order[layer.0].iter() {
                match path {
                    LocalPath::Wall { index, seam } => {
                        let walls = &part.walls[layer.0];
                        let wall = &walls.loops[index];
                        let ring = &wall.points;
                        let n = ring.len();
                        for i in seam..seam + n {
                            extrude(
                                ring[i % n],
                                ring[(i + 1) % n],
                                MoveKind::Wall { depth: wall.depth },
                                wall.width_um,
                            );
                        }
                    }
                    LocalPath::Line { fill, index, reverse } => {
                        let lines = match fill {
                            Fill::Bottom => &part.bottom_skin,
                            Fill::InternalBridge => &part.internal_bridges,
                            Fill::Bridge => &part.external_bridges,
                            Fill::Top => &part.top_skin,
                            Fill::Sparse => &part.infill,
                        };
                        let lines = &lines[layer.0];
                        let [mut a, mut b] = lines.segments[index];
                        if reverse {
                            std::mem::swap(&mut a, &mut b);
                        }
                        extrude(a, b, MoveKind::Line(fill), lines.width_um);
                    }
                }
            }
            let end = plan.moves.len();
            if end > first_move {
                let run = crate::LayerRun {
                    layer,
                    moves: first_move..end,
                };
                if let Some(last) = by_layer.last_mut().filter(|l| l.layer == layer) {
                    last.moves.end = end;
                } else {
                    by_layer.push(run.clone());
                }
                by_object.push(run);
            }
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
        untangle(&mut routed, &[]);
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
        untangle(&mut mixed, &[]);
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
