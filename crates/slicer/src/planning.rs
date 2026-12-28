//! FDM motion planning. The local stage refers to immutable geometry by
//! index. Place deposits, plan transfers, then expand the agreed XYZ routes.
mod islands;
mod monotonic;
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
    pub section_xy: crate::SectionXY,
    pub section_z: crate::SectionZ,
    /// `min_layer_height` of the nozzle, or zero for Studio's default. With centred sections it
    /// decides on the last bits of the heights of layers.
    pub min_layer_um: u32,
    /// Per-layer morphological closing after cutting. Zero leaves open cracks.
    pub slice_closing_radius_um: u32,
    pub bridges: crate::BridgeSettings,
    /// Studio Classic offsets and variable-width residual paths.
    pub classic: Option<crate::ClassicSettings>,
    pub surfaces: Option<crate::SurfaceSettings>,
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
    /// Deposited winding, independent of routing and contour orientation.
    pub loop_direction: crate::LoopDirection,
    pub routing: Routing,
    pub sequence: Sequence,
    pub travel: Travel,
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

impl Planning {
    /// `gap_raft_object`, whether there is one.
    pub(crate) fn raft_gap(&self, layer_um: u32) -> bool {
        let gap = f64::from(self.raft_gap_nm.abs()) / 1e6;
        if self.raft_gap_nm < 0 {
            return (gap / (f64::from(layer_um) / 1000.) + 1e-4).round() > 0.;
        }
        gap > 0.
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
    /// Fills of the first layer. Only Studio's order tells them, and top surfaces, apart.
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

/// `enable_arc_fitting`: how Studio's algorithms write curves. The older ones only know lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Curves {
    #[default]
    Arcs,
    Lines,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Seam {
    /// Back, in Studio's words.
    #[default]
    Rear,
    /// Studio has no such seams.
    Front,
    Aligned,
    /// Close to the nozzle. Only Studio's order knows it.
    Nearest,
    /// Only Studio's order knows it.
    Random,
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

/// One continuous path. Walls follow the selected traversal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalPath {
    Wall {
        index: usize,
        /// First directed source edge. See PlacedPaths::wall_starts for the exact endpoints.
        seam: usize,
    },
    /// Directed vertex indices on one open gap centreline.
    GapRun {
        index: usize,
        from: usize,
        to: usize,
    },
    /// Address a whole stroke or polyline, including unsplit gap and thin wall paths.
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
    pub wall_beads: Artifact<crate::WallBeads>,
    pub gaps: Artifact<crate::GapPaths>,
    pub sparse: Artifact<crate::ConnectedInfill>,
    pub top: Artifact<InfillPaths>,
    pub bottom: Artifact<InfillPaths>,
    pub solids: Artifact<crate::SolidPaths>,
    pub internal: Artifact<crate::BridgeLines>,
    pub external: Artifact<crate::BridgeLines>,
}

impl LocalPath {
    fn top_pass(self, top: &InfillPaths) -> Option<usize> {
        match self {
            Self::Line {
                fill: Fill::Top,
                index,
                ..
            } => top.runs.get(index).map(|run| run.pass),
            _ => None,
        }
    }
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
            Fill::Brim | Fill::Gap | Fill::ThinWall => {
                let p = &self.gaps.paths[index].points;
                [p[0], *p.last().unwrap()]
            }
            Fill::InternalBridge | Fill::Bridge => {
                let lines = if fill == Fill::Bridge {
                    external
                } else {
                    internal
                };
                let p = &lines.paths[index].points;
                [p[0], *p.last().unwrap()]
            }
            Fill::Top => top.segments[index],
            Fill::Bottom => {
                let (edges, _) = bottom.run(index);
                [edges[0][0], edges.last().unwrap()[1]]
            }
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
            let [start, end] = match path {
                LocalPath::GapRun { index, from, to } => {
                    let p = &self.gaps.paths[index].points;
                    [p[from], p[to]]
                }
                LocalPath::Line {
                    fill,
                    index,
                    reverse,
                } if fill != Fill::ThinWall => self.line_ends(fill, index, reverse),
                _ => {
                    previous = None;
                    continue;
                }
            };
            let pass = path.top_pass(&self.top);
            if let Some((from, prior)) = previous
                && from != start
            {
                // In-pass zero-flow moves never enter the ordinary
                // infill retraction exception or its spatial index.
                let linked = pass.is_some()
                    && pass == prior
                    && crate::skin::monotonic::short_link([from, start], self.top.width_um);
                if !linked {
                    gaps.push([from, start]);
                }
            }
            previous = Some((end, pass));
        }
        gaps
    }
}

/// All policies keep wall seams and whole chains. Shorter also selects
/// among local alternatives in scheduled plate order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Routing {
    Scanlines,
    #[default]
    Shorter,
    /// Chain slice contours, then route the walls and fill of each island locally.
    Studio,
}

#[derive(Hash)]
pub(crate) struct OrderPaths {
    pub shorter: bool,
}

pub(crate) type RoutingInput = (
    Artifact<LayerPaths>,
    Artifact<(Artifact<crate::WallNesting>, Artifact<Vec<WallStart>>)>,
);
impl Stage for OrderPaths {
    type Input = (Artifact<RoutingInput>, Artifact<Vec<usize>>);
    type Output = LocalOrder;
    const NAME: &'static str = "Order paths";
    const VERSION: u32 = 15;
    fn settings(&self) -> String {
        let policy = if self.shorter {
            "directed nested walls · island infill · open solids by pass"
        } else {
            "alternating scanlines"
        };
        format!("Inner walls first · {policy}")
    }
    fn run(&self, (base, islands): &Self::Input) -> Result<LocalOrder> {
        let (input, layout) = &**base;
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
        let attached = input.gaps.paths.len() - input.gaps.top_count;
        for (index, path) in input.gaps.paths[..attached].iter().enumerate() {
            order.push(LocalPath::Line {
                fill: path.fill,
                index,
                reverse: false,
            });
        }
        // Clipping around holes can split a scanline. Reverse the order of
        // its fragments as well as their directions on every other row.
        for (fill, lines) in [(Fill::Bridge, external), (Fill::InternalBridge, internal)] {
            scanlines(&mut order, fill, &lines.paths, |p| {
                [p.points[0], p.points[1]]
            });
        }
        if bottom.runs.is_empty() {
            scanlines(&mut order, Fill::Bottom, &bottom.segments, |s| *s);
        } else {
            order.extend((0..bottom.runs.len()).map(|index| LocalPath::Line {
                fill: Fill::Bottom,
                index,
                reverse: false,
            }));
        }
        if !islands.is_empty() || input.gaps.top_count > 0 {
            let at = order
                .last()
                .map_or([0, 0], |&path| Candidate::new(path, input, starts).end);
            monotonic::append(&mut order, at, top, islands, &input.gaps);
        } else {
            scanlines(&mut order, Fill::Top, &top.segments, |s| *s);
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
        if self.shorter {
            shorten(&mut order, input, nesting, starts, !islands.is_empty());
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
    /// Monotonic residuals and directed loops cannot enter the reversible gap pool.
    fixed_gap: bool,
    path: LocalPath,
    start: Point,
    end: Point,
}

impl Candidate {
    fn new(path: LocalPath, input: &LayerPaths, starts: &[WallStart]) -> Self {
        let [start, end] = match path {
            LocalPath::Wall { index, .. } => [starts[index].entry, starts[index].exit],
            LocalPath::GapRun { index, from, to } => {
                let p = &input.gaps.paths[index].points;
                [p[from], p[to]]
            }
            LocalPath::Line {
                fill,
                index,
                reverse,
            } => input.line_ends(fill, index, reverse),
        };
        let fixed_gap = matches!(path,
            LocalPath::Line { fill: Fill::Brim | Fill::Gap | Fill::ThinWall, index, .. }
            if input.gaps.paths[index].from_loop || index >= input.gaps.paths.len() - input.gaps.top_count
        );
        Self {
            path,
            start,
            end,
            fixed_gap,
        }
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
        match &mut self.path {
            LocalPath::Wall { .. } => return,
            LocalPath::Line { reverse, .. } => *reverse = !*reverse,
            LocalPath::GapRun { from, to, .. } => std::mem::swap(from, to),
        }
        std::mem::swap(&mut self.start, &mut self.end);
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
                    LocalPath::Line { .. } | LocalPath::GapRun { .. } => squared(at, p.end),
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
    monotonic: bool,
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
    let free = |p: &Candidate| {
        !p.fixed_gap
            && match p.path {
                LocalPath::Line {
                    fill: Fill::Top, ..
                } => !monotonic,
                LocalPath::Line {
                    fill: Fill::Bottom, ..
                } => input.bottom.runs.is_empty(),
                _ => p.solid_index().is_none(),
            }
    };
    for group in
        paths[1..last].chunk_by_mut(|a, b| free(a) && free(b) && same_role(a.path, b.path, walls))
    {
        if free(&group[0]) {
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
        free(a) && free(b) && same_role(a.path, b.path, walls)
    });
    islands::chain_openings(&mut paths, &input.solids);
    shorten_solids(&mut paths, &input.solids);
    islands::order_solids(&mut paths, &input.solids);
    islands::improve(&mut paths, input, nesting);
    if before - travel_length(&paths) > 1e-6 {
        for (original, p) in order.iter_mut().zip(paths) {
            *original = p.path;
        }
    }
}

// Adapted from Bambu Studio v02.09.02.62, FillFloatingConcentric.cpp
// (toplogic_sort_extruisons). Studio chooses the nearest available path
// subject to inset dependencies. The shell generator emits those passes in
// order, so only open fragments of the current pass are available. A loop
// stays fixed even though seam clipping left distinct endpoints.
fn shorten_solids(paths: &mut [Candidate], solids: &crate::SolidPaths) {
    if solids.paths.is_empty() {
        return;
    }
    let pass = |p: &Candidate| {
        let s = &solids.paths[p.solid_index()?];
        s.reversible().then_some(s.pass)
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
    /// A Classic perimeter printed with the external bridge cross section.
    /// Keep the nominal inner width for volume before footprint rounding.
    OverhangWall {
        depth: u8,
        nominal_um: u32,
    },
    Line(Fill),
}

impl MoveKind {
    pub fn wall_depth(self) -> Option<u8> {
        match self {
            Self::Wall { depth } | Self::OverhangWall { depth, .. } => Some(depth),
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
    /// Only consecutive fill paths of one object on one layer can use a local exception.
    pub fill_pair: Option<(ObjectId, LayerId)>,
    /// Two adjacent rows of the final monotonic pass form a multipath.
    /// This describes the geometry before any machine travel policy.
    pub top_link: bool,
}

impl Gap {
    /// Between the end of one deposit and the start of the next. Links of top rows are found
    /// later.
    pub(crate) fn new(before_deposit: usize, [prev, next]: [&Move; 2], to: Position) -> Self {
        let fills = prev.kind.is_fill()
            && next.kind.is_fill()
            && (prev.object, prev.layer) == (next.object, next.layer)
            && prev.to[2] == to[2];
        Self {
            before_deposit,
            from: prev.to,
            to,
            fill_pair: fills.then_some((next.object, next.layer)),
            top_link: false,
        }
    }
}

#[derive(Default, Hash)]
pub struct DepositPlan {
    pub start: Option<Position>,
    pub deposits: Vec<Move>,
    pub gaps: Artifact<Vec<Gap>>,
    /// Half-open deposit ranges, one per printed perimeter, in visit order.
    /// Two touching paths can have no intervening gap. Keep actual loop
    /// identity independent of the transfer policy and gap fingerprint.
    pub wall_loops: Vec<std::ops::Range<usize>>,
    /// VariableWidth.cpp promotes a closed gap or thin wall to an
    /// ExtrusionLoop before seam clipping. Preserve that provenance
    /// separately from perimeters and from nearby open endpoints.
    pub variable_loops: Vec<std::ops::Range<usize>>,
    /// Contiguous ranges of single-segment monotonic top rows, split
    /// at pass boundaries and intervening features, including gap fill.
    pub top_passes: Vec<std::ops::Range<usize>>,
    /// Sorted deposit indices of extrusion entities, including touching
    /// paths. Separate from gaps so a split never implies a transfer.
    pub extrusion_starts: Vec<usize>,
}

impl DepositPlan {
    /// Studio's VariableWidth.cpp groups complete loops, but gives each
    /// constant-width run of an open line its own ExtrusionPath. Preserve
    /// those boundaries even when the next path starts at the same XY.
    pub(crate) fn record_extrusion(&mut self, start: usize, looped: bool) {
        let path = &self.deposits[start..];
        if path.is_empty() {
            return;
        }
        self.extrusion_starts.push(start);
        if looped {
            let range = start..self.deposits.len();
            match path[0].kind {
                MoveKind::Line(Fill::Brim | Fill::Gap | Fill::ThinWall) => self.variable_loops.push(range),
                kind if kind.wall_depth().is_some() => self.wall_loops.push(range),
                _ => {}
            }
        } else {
            for (i, [a, b]) in path.array_windows().enumerate() {
                if a.width_um != b.width_um || a.kind != b.kind {
                    self.extrusion_starts.push(start + i + 1);
                }
            }
        }
    }

    pub(crate) fn extrusion_before(&self, end: usize) -> Option<usize> {
        let n = self.extrusion_starts.partition_point(|&i| i < end);
        n.checked_sub(1).map(|i| self.extrusion_starts[i])
    }

    pub(crate) fn top_pass_before(&self, end: usize) -> Option<usize> {
        let i = self.top_passes.partition_point(|r| r.end < end);
        self.top_passes
            .get(i)
            .filter(|r| r.start < end)
            .map(|r| r.start)
    }

    /// Studio's extrusion_entities_append_paths_with_wipe groups rows
    /// after ordering. The original top sweep belongs to the spacing
    /// mask. Gap fill inserted later must break adjacency here.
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
            && crate::skin::monotonic::short_link([[x, y], [u, v]], a.width_um)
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
                        let (kind, width) = self.wall_beads[layer.0].strand(wall, [a, b]);
                        extrude(a, b, kind, width);
                    }
                }
                LocalPath::GapRun { index, from, to } => {
                    let p = &self.gap_paths[layer.0].paths[index];
                    if from < to {
                        for i in from..to {
                            extrude(
                                p.points[i],
                                p.points[i + 1],
                                MoveKind::Line(Fill::Gap),
                                p.widths_um[i],
                            );
                        }
                    } else {
                        for i in (to..from).rev() {
                            extrude(
                                p.points[i + 1],
                                p.points[i],
                                MoveKind::Line(Fill::Gap),
                                p.widths_um[i],
                            );
                        }
                    }
                }
                LocalPath::Line {
                    fill: fill @ (Fill::Brim | Fill::Gap | Fill::ThinWall),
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
                        extrude(a, b, MoveKind::Line(role), path.edge_width_um(i));
                    }
                }
                LocalPath::Line {
                    fill,
                    index,
                    reverse,
                } => {
                    if fill == Fill::Bottom {
                        let (edges, width) = self.bottom_skin[layer.0].run(index);
                        if reverse {
                            for &[a, b] in edges.iter().rev() {
                                extrude(b, a, MoveKind::Line(fill), width);
                            }
                        } else {
                            for &[a, b] in edges {
                                extrude(a, b, MoveKind::Line(fill), width);
                            }
                        }
                        continue;
                    }
                    let (path, width) = match fill {
                        Fill::VerticalShell | Fill::FloatingShell | Fill::Solid => {
                            unreachable!("solid paths handled separately")
                        }
                        Fill::Brim | Fill::Gap | Fill::ThinWall => {
                            unreachable!("variable paths handled separately")
                        }
                        Fill::Bottom => unreachable!("bottom runs handled above"),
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
                        gaps.push(Gap::new(plan.deposits.len(), [prev, &m], start));
                    }
                    plan.deposits.push(m);
                };
                part.for_each_segment(layer, std::slice::from_ref(path), extrude);
                let looped = match *path {
                    LocalPath::Wall { .. } => true,
                    LocalPath::Line {
                        fill: Fill::Brim | Fill::Gap | Fill::ThinWall,
                        index,
                        ..
                    } => part.gap_paths[layer.0].paths[index].from_loop,
                    // Concentric fills clip the seam before variable-width
                    // conversion. A clipped loop is an open extrusion here.
                    LocalPath::Line {
                        fill: Fill::Solid,
                        index,
                        ..
                    } => {
                        let p = &part.solid_paths[layer.0].paths[index].points;
                        p.first() == p.last()
                    }
                    _ => false,
                };
                plan.record_extrusion(first, looped);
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
            + out.extrusion_starts.capacity() * size_of::<usize>()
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
            fill_pair: Some((row.object, row.layer)),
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
    fn a_wall_exit_is_neither_a_possible_entry_nor_a_reversible_path() {
        let wall = |index, start, end| Candidate {
            fixed_gap: false,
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
                component: None,
                widths_um: Vec::new(),
                points: vec![start, end],
                width_um: 420,
                pass,
                vertical: true,
                monotonic: false,
                from_loop,
                floating: vec![false],
            });
            paths.push(Candidate {
                fixed_gap: false,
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
                component: None,
                widths_um: Vec::new(),
                points: vec![[100, 0], [0, 0]],
                width_um: 420,
                pass: 0,
                vertical: false,
                monotonic: false,
                from_loop: false,
                floating: vec![false],
            }],
            ..Default::default()
        };
        let anchor = |x| Candidate {
            fixed_gap: false,
            path: LocalPath::Wall { index: 0, seam: 0 },
            start: [x, 0],
            end: [x, 0],
        };
        let stroke = Candidate {
            fixed_gap: false,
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
            fixed_gap: false,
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
