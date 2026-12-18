//! FDM motion planning. The local stage refers to immutable geometry by
//! index. Only the final stage resolves placement and connects visits.
use crate::{InfillPaths, LayerId, PlatePaths, Point, WallPaths};
use mesh::ObjectId;
use pipeline::{Artifact, Result, Stage};
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Planning {
    pub job: crate::JobSettings,
    pub widths: LineWidths,
    pub seam: Seam,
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

type LayerPaths = (
    Artifact<(Artifact<WallPaths>, Artifact<InfillPaths>)>,
    Artifact<(Artifact<InfillPaths>, Artifact<InfillPaths>)>,
);

impl Stage for Seam {
    type Input = LayerPaths;
    type Output = LocalOrder;
    const NAME: &'static str = "Order paths";
    fn settings(&self) -> String {
        format!("{self:?} seam · inner walls first · alternating lines")
    }
    fn run(&self, input: &LayerPaths) -> Result<LocalOrder> {
        let (walls, sparse) = &*input.0;
        let (top, bottom) = &*input.1;
        let mut order = Vec::new();
        let mut indices: Vec<_> = (0..walls.loops.len()).collect();
        indices.sort_by_key(|&i| Reverse(walls.loops[i].depth));
        for index in indices {
            let ring = &walls.loops[index].points;
            let seam = (0..ring.len())
                .min_by_key(|&i| {
                    let [x, y] = ring[i];
                    (if *self == Self::Rear { -y } else { y }, x)
                })
                .ok_or("Empty wall loop")?;
            order.push(LocalPath::Wall { index, seam });
        }
        // Clipping around holes can split a scanline. Reverse the order of
        // its fragments as well as their directions on every other row.
        for (fill, lines) in [(Fill::Bottom, bottom), (Fill::Top, top), (Fill::Sparse, sparse)] {
            let mut first = 0;
            let mut reverse = false;
            for row in lines.segments.chunk_by(|a, b| {
                let axis = usize::from(a[0][0] != a[1][0]);
                a[0][axis] == b[0][axis]
            }) {
                for j in 0..row.len() {
                    let index = first + if reverse { row.len() - 1 - j } else { j };
                    order.push(LocalPath::Line { fill, index, reverse });
                }
                reverse = !reverse;
                first += row.len();
            }
        }
        Ok(order)
    }
    fn bytes(order: &LocalOrder) -> usize {
        order.capacity() * size_of::<LocalPath>()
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
