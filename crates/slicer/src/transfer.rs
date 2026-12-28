//! A transfer is planned before XYZ expansion. Retraction eligibility is a
//! property of the original gap. Wiping can change the departure point, but
//! never the decision, deposited material or the destination.
use crate::{
    Branch, DepositPlan, Gap, InfillLinks, LayerId, LayerPort, Placement, Planning, Position, Regions,
    RetractionPlan, RetractionSettings, SpeedPlan, Transfer, TransferPlan, Travel, geometry,
    machine::xy_um,
};
use pipeline::{Artifact, Boundary, Port, Result, Stage, Window};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HopStrategy {
    #[default]
    Normal,
    Slope,
    Spiral,
    Auto,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HopSettings {
    /// Zero disables retraction lifts. Limits refer to the departure plane.
    pub height_um: u32,
    pub strategy: HopStrategy,
    pub above_um: u32,
    /// None has no limit. Zero only lifts from the bed, so never after a path.
    pub below_um: Option<u32>,
}

impl HopSettings {
    /// Whether the nozzle lifts from a height.
    pub(crate) fn lifts_at(self, z_um: i64) -> bool {
        self.height_um > 0
            && z_um >= self.above_um.into()
            && self.below_um.is_none_or(|below| z_um <= below.into())
    }

    /// Omit disabled strategy and bounds from planner and replay cache keys.
    pub(crate) fn effective(self) -> Self {
        if self.height_um == 0 {
            Self::default()
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WipeSettings {
    pub enabled: bool,
    /// Maximum XY length retraced at the end of one stroke.
    pub distance_um: u32,
    /// Fraction retracted before motion, from 0 to 100. At 100 the wipe is omitted.
    pub before_percent: u32,
}

impl Default for WipeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            distance_um: 2000,
            before_percent: 0,
        }
    }
}

impl WipeSettings {
    /// Omit the lengths of a disabled wipe from cache keys.
    pub(crate) fn effective(self) -> Self {
        if self.enabled { self } else { Self::default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiftKind {
    Direct,
    Normal,
    Slope,
    Spiral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetractionDecision {
    Direct,
    /// A zero-flow multipath leg beyond the normal retraction threshold.
    TopLink,
    Infill,
    Retract,
}

#[derive(Clone, Copy, Hash)]
pub(crate) struct Rules {
    enabled: bool,
    threshold_um: u32,
    layer_change: bool,
}
impl From<RetractionSettings> for Rules {
    fn from(s: RetractionSettings) -> Self {
        Self {
            enabled: s.distance_um > 0,
            threshold_um: s.min_travel_um,
            layer_change: s.on_layer_change,
        }
    }
}
impl Rules {
    pub(crate) fn decide(
        self,
        gap: &Gap,
        top_link: bool,
        skip: impl FnOnce() -> Result<bool>,
    ) -> Result<RetractionDecision> {
        if !self.enabled {
            return Ok(RetractionDecision::Direct);
        }
        if self.layer_change && gap.from[2] != gap.to[2] {
            return Ok(RetractionDecision::Retract);
        }
        let d = xy_um(gap.from, gap.to);
        Ok(if d == 0. || d < f64::from(self.threshold_um) {
            RetractionDecision::Direct
        } else if top_link && gap.from[2] == gap.to[2] {
            RetractionDecision::TopLink
        } else if gap.fill_pair.is_some() && skip()? {
            RetractionDecision::Infill
        } else {
            RetractionDecision::Retract
        })
    }
}
type Pair<A, B> = (Artifact<A>, Artifact<B>);
impl Stage for Rules {
    type Input = Pair<Vec<Gap>, crate::PlacedLayers<InfillLinks>>;
    type Output = Vec<RetractionDecision>;
    const NAME: &'static str = "Retract gaps";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "Original endpoints · minimum {:.3} mm · layer change {} · direct top multipaths",
            self.threshold_um as f64 / 1000.,
            self.layer_change
        )
    }
    fn run(&self, (gaps, local): &Self::Input) -> Result<Self::Output> {
        let lookup = crate::placed_layers(local)?;
        gaps.iter()
            .map(|g| self.decide(g, g.top_link, || crate::retraction::eligible(g, &lookup)))
            .collect()
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<RetractionDecision>()
    }
}

/// Certify that the link lies inside the union of the two deposited
/// beads. Either the end caps overlap, or one cap reaches the adjacent
/// stroke before it ends. Each bead is convex, so a shared point on the
/// link suffices. Reserve a micron for rounding the final wipe position.
pub(crate) fn covered_top_link(entry: Position, link: &Gap, exit: Position, width_um: i64) -> bool {
    let length = xy_um(link.from, link.to);
    let r = width_um as f64 / 2. - 1.;
    if length == 0.
        || length > 3. * width_um as f64
        || r <= 0.
        || entry[2] != link.from[2]
        || link.from[2] != link.to[2]
        || link.to[2] != exit[2]
    {
        return false;
    }
    if length < 2. * r {
        return true;
    }
    let [a, b, c, d] = [entry, link.from, link.to, exit].map(|[x, y, _]| [x as f64, y as f64]);
    let reaches = |p, q, end| {
        let cap = geometry::along(p, geometry::sub(q, p), r / length);
        geometry::distance2(cap, q, end) < r * r
    };
    reaches(b, c, d) || reaches(c, b, a)
}

/// Follow the start of a supported loop or retrace the last path, including
/// supported zero-flow links within one monotonic top pass.
pub type WipePaths = Vec<Vec<Position>>;
#[derive(Hash)]
struct Wipe {
    distance_um: u32,
}
impl Stage for Wipe {
    type Input = Pair<DepositPlan, Vec<RetractionDecision>>;
    type Output = WipePaths;
    const NAME: &'static str = "Wipe paths";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!(
            "Loops · reverse paths and supported top links · up to {:.3} mm",
            self.distance_um as f64 / 1000.
        )
    }
    fn run(&self, (plan, choices): &Self::Input) -> Result<WipePaths> {
        if plan.gaps.len() != choices.len() {
            return Err("Missing wipe decisions".into());
        }
        let mut paths = Vec::with_capacity(choices.len());
        let mut first = 0;
        if choices.is_empty() {
            return Ok(paths);
        }
        let start_position = plan.start.ok_or("Missing initial deposit")?;
        let mut origin = start_position;
        for (k, (g, decision)) in plan.gaps.iter().zip(choices.iter()).enumerate() {
            let mut path = vec![];
            if *decision == RetractionDecision::Retract {
                let mut left = f64::from(self.distance_um);
                let mut from = g.from;
                let mut follow = |from: Position, to: Position| {
                    let len = xy_um(from, to);
                    if len == 0. || to[2] != from[2] {
                        return false;
                    }
                    let end = if len <= left {
                        to
                    } else {
                        towards(from, to, left / len)
                    };
                    if end == from {
                        return false;
                    }
                    path.push(end);
                    left -= len;
                    left >= 1.
                };
                let last = plan.deposits[g.before_deposit - 1];
                // Studio v02.09.02.62, GCode::extrude_loop and Wipe::wipe.
                // Start at the real departure after seam clipping. The
                // chord to the second point stays within the first bead's
                // radius if the departure lies in its round start cap.
                let loop_start = plan.loop_ending_at(g.before_deposit);
                let begin = plan
                    .extrusion_before(g.before_deposit)
                    .ok_or("Missing extrusion before wipe")?
                    .max(loop_start.unwrap_or(first))
                    .max(first);
                let head = plan.deposits[begin];
                let forward = loop_start == Some(first)
                    && begin == first
                    && origin[2] == from[2]
                    && head.to != from
                    && xy_um(origin, from) * 2. < head.width_um as f64;
                for leg in 0..g.before_deposit - begin {
                    let i = if forward {
                        begin + leg
                    } else {
                        g.before_deposit - 1 - leg
                    };
                    let m = plan.deposits[i];
                    if (m.object, m.layer, m.kind) != (last.object, last.layer, last.kind)
                        || (!forward && m.to != from)
                    {
                        break;
                    }
                    let to = if forward {
                        m.to
                    } else if i == first {
                        origin
                    } else {
                        plan.deposits[i - 1].to
                    };
                    if !follow(from, to) {
                        break;
                    }
                    from = to;
                }
                // Studio v02.09.02.62, ExtrusionEntity.hpp:631–680 and
                // GCode::extrude_multi_path. The return goes along the
                // same zero-flow links, but only where earlier direct
                // moves are covered by the two deposited strokes.
                if last.kind == crate::MoveKind::Line(crate::Fill::Top)
                    && first + 1 == g.before_deposit
                    && from == origin
                    && let Some(start) = plan.top_pass_before(g.before_deposit)
                {
                    let mut row = first;
                    for i in (0..k).rev() {
                        if row <= start {
                            break;
                        }
                        let link = &plan.gaps[i];
                        let prev = plan.deposits[row - 1];
                        let entry = if row == 1 {
                            start_position
                        } else if i > 0 && plan.gaps[i - 1].before_deposit == row - 1 {
                            plan.gaps[i - 1].to
                        } else {
                            break;
                        };
                        if choices[i] != RetractionDecision::Direct
                            || link.before_deposit != row
                            || link.to != from
                            || link.from != prev.to
                            || (prev.object, prev.layer, prev.kind, prev.width_um)
                                != (last.object, last.layer, last.kind, last.width_um)
                            || !covered_top_link(entry, link, plan.deposits[row].to, last.width_um)
                            || !follow(from, link.from)
                            || !follow(link.from, entry)
                        {
                            break;
                        }
                        row -= 1;
                        from = entry;
                    }
                }
                // Do not collapse the gap and put two E-only events at the
                // same address. An ordinary retract is always a valid fallback.
                if path.last() == Some(&g.to) {
                    path.clear();
                }
            }
            paths.push(path);
            first = g.before_deposit;
            origin = g.to;
        }
        Ok(paths)
    }
    fn bytes(out: &WipePaths) -> usize {
        out.capacity() * size_of::<Vec<Position>>()
            + out
                .iter()
                .map(|v| v.capacity() * size_of::<Position>())
                .sum::<usize>()
    }
}

fn towards(a: Position, b: Position, t: f64) -> Position {
    std::array::from_fn(|i| a[i] + ((b[i] - a[i]) as f64 * t).round() as i64)
}

/// Whether the overhangs under a travel decide how it lifts. Only Auto needs them.
pub(crate) fn lifts_by_areas(p: &Planning) -> bool {
    p.travel == Travel::Direct
        && p.hop.height_um > 0
        && p.hop.strategy == HopStrategy::Auto
        && p.machine.retraction.distance_um > 0
}

/// The overhangs for routes of the µm grid. Keep both inputs in object space
/// and use the process width independently of the resolved bead widths.
pub(crate) fn areas(p: Planning, regions: &LayerPort<Regions>) -> Option<LayerPort<Regions>> {
    lifts_by_areas(&p).then(|| {
        regions
            .window(-1..=0, Boundary::Empty)
            .expect("adjacent layers")
            .map_first(OverhangArea::Bed, OverhangArea::Compare(p.widths.base_um))
    })
}
#[derive(Hash)]
enum OverhangArea {
    Bed,
    Compare(u32),
}

// Adapted from Bambu Studio v02.09.02.62, PrintObject.cpp
// PrintObject::detect_overhangs_for_lift (AGPL-3.0-only). No rafts or
// supports. Use Studio's default miter limit and round at polygon output.
fn overhangs(now: &Regions, prev: &Regions, width_um: u32) -> Result<Regions> {
    if width_um == 0 {
        return geometry::difference(now, prev);
    }
    let inset = |rings: &Regions, distance| geometry::Insets::with_miter_limit(rings, 3.).at_um(distance);
    let width = f64::from(width_um);
    let supported = inset(prev, -0.3 * width)?;
    let residual = geometry::difference(now, &supported)?;
    if residual.is_empty() {
        return Ok(residual);
    }
    let core = inset(&residual, 0.1 * width)?;
    inset(&core, -0.1 * width)
}

impl Stage for OverhangArea {
    type Input = Window<Regions>;
    type Output = Regions;
    const NAME: &'static str = "Hop areas";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        match self {
            Self::Bed => "empty".into(),
            Self::Compare(width) => format!(
                "{:.3} mm base width · expand previous layer by 30% · open residual by 10%",
                f64::from(*width) / 1000.
            ),
        }
    }
    fn run(&self, w: &Self::Input) -> Result<Regions> {
        let Self::Compare(width) = self else {
            return Ok(vec![]);
        };
        let prev = w.at(-1).ok_or("Missing previous layer")?;
        let now = w.at(0).ok_or("Missing current layer")?;
        if now.is_empty() || now.fingerprint() == prev.fingerprint() {
            return Ok(vec![]);
        }
        overhangs(now, prev, *width)
    }
    fn bytes(out: &Regions) -> usize {
        crate::stages::Normalize::bytes(out)
    }
}

const SLOPE: f64 = std::f64::consts::PI / 60.; // three degrees
pub const SPIRAL_LEGS: usize = 32;
const PROTECT_UM: i64 = 400;
type HazardLayers = crate::PlacedLayers<Regions>;

/// Auto tests only same-layer retractions. Layer changes have a separate
/// spiral policy, and the final height and bed limits apply in Route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Crossing {
    Skipped,
    Clear,
    Overhang,
}

// Adapted from Bambu Studio v02.09.02.62, GCode.cpp GCode::travel_to
// and GCode::needs_retraction (AGPL-3.0-only). Clip the original straight
// gap to the single nozzle's climb distance. Wipe geometry isn't an input.
#[derive(Hash)]
struct Crossings {
    height_um: u32,
}
type DecidedGaps = Pair<Vec<Gap>, Vec<RetractionDecision>>;
impl Stage for Crossings {
    type Input = Pair<DecidedGaps, HazardLayers>;
    type Output = Vec<Crossing>;
    const NAME: &'static str = "Crossings";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "Before wipe · {:.3} mm rise at 3° · protect last 0.4 mm",
            f64::from(self.height_um) / 1000.
        )
    }
    fn run(&self, (inputs, areas): &Self::Input) -> Result<Self::Output> {
        let (gaps, decisions) = &**inputs;
        if gaps.len() != decisions.len() || areas.0.len() != areas.1.len() {
            return Err("Inconsistent crossing inputs".into());
        }
        let run = f64::from(self.height_um) / SLOPE.tan();
        gaps.iter()
            .zip(decisions.iter())
            .map(|(gap, decision)| {
                if *decision != RetractionDecision::Retract || gap.from[2] != gap.to[2] {
                    Ok(Crossing::Skipped)
                } else {
                    crossing(areas, *gap, run)
                }
            })
            .collect()
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<Crossing>()
    }
}

fn crossing(areas: &HazardLayers, gap: Gap, run: f64) -> Result<Crossing> {
    let Gap { from, to, .. } = gap;
    let d = xy_um(from, to);
    let end = towards(from, to, (run / d).min(1.));
    for (instance, stack) in areas.0.iter().zip(areas.1.iter()) {
        let [dx, dy] = instance.offset_um()?;
        let line = [from, end].map(|[x, y, _]| [x - dx, y - dy]);
        let top = |i| stack.schedule().span_um(LayerId(i)).unwrap().end as i64;
        let mut n = 0;
        let mut hi = stack.len();
        while n < hi {
            let mid = (n + hi) / 2;
            if top(mid) <= from[2] {
                n = mid + 1;
            } else {
                hi = mid;
            }
        }
        for i in (0..n).rev() {
            if top(i) < from[2] - PROTECT_UM {
                break;
            }
            if geometry::intersects(&stack[i], line)? {
                return Ok(Crossing::Overhang);
            }
        }
    }
    Ok(Crossing::Clear)
}

fn spiral(from: Position, to: Position, rise: i64, bed: [i64; 2]) -> Option<Vec<Position>> {
    // One helical turn, linearized once on the same integer grid as all
    // other moves. At 0.4 mm lift, radial chord error is below 0.007 mm.
    let radius = rise as f64 / (std::f64::consts::TAU * SLOPE.tan());
    let length = xy_um(from, to);
    let dx = (to[0] - from[0]) as f64 / length;
    let dy = (to[1] - from[1]) as f64 / length;
    for sign in [1., -1.] {
        let c = [-dy * radius * sign, dx * radius * sign];
        if (0..2).any(|i| {
            let mid = from[i] as f64 + c[i];
            mid - radius < 0. || mid + radius > bed[i] as f64
        }) {
            continue;
        }
        let mut points = Vec::with_capacity(SPIRAL_LEGS + 2);
        for n in 1..=SPIRAL_LEGS {
            let t = n as f64 / SPIRAL_LEGS as f64;
            let (sin, cos) = (std::f64::consts::TAU * t).sin_cos();
            let point = [
                from[0] + (c[0] * (1. - cos) + c[1] * sin).round() as i64,
                from[1] + (c[1] * (1. - cos) - c[0] * sin).round() as i64,
                from[2] + (rise as f64 * t).round() as i64,
            ];
            if point == points.last().copied().unwrap_or(from) {
                return None;
            }
            points.push(point);
        }
        return Some(points);
    }
    None
}

#[derive(Hash)]
struct Route {
    hop: HopSettings,
    bed: Option<[i64; 2]>,
}
impl Route {
    fn plan(
        &self,
        gap: Gap,
        wipe: &[Position],
        lift: bool,
        crossing: Option<Crossing>,
    ) -> Result<Transfer> {
        // A wipe may introduce or remove a crossing. Keep Studio's choice
        // from the original gap in both cases. Construct the actual climb,
        // including the spiral fit check, from the end of the wipe.
        let from = wipe.last().copied().unwrap_or(gap.from);
        let to = gap.to;
        let xy = from[..2] != to[..2];
        let h = self.hop;
        let enabled = lift && xy && h.lifts_at(from[2]);
        let height = if enabled { i64::from(h.height_um) } else { 0 };
        let z = from[2]
            .checked_add(height)
            .ok_or("Transfer height overflow")?
            .max(to[2]);
        let mut points = wipe.to_vec();
        let mut kind = LiftKind::Direct;
        if xy && z > from[2] {
            let rise = z - from[2];
            let run = rise as f64 / SLOPE.tan();
            kind = if !enabled || z == to[2] {
                LiftKind::Direct
            } else {
                match h.strategy {
                    HopStrategy::Normal => LiftKind::Normal,
                    HopStrategy::Slope => LiftKind::Slope,
                    HopStrategy::Spiral => LiftKind::Spiral,
                    HopStrategy::Auto if from[2] != to[2] => LiftKind::Spiral,
                    HopStrategy::Auto => match crossing {
                        Some(Crossing::Overhang) => LiftKind::Spiral,
                        Some(Crossing::Clear) => LiftKind::Slope,
                        _ => return Err("Missing Auto lift crossing".into()),
                    },
                }
            };
            match kind {
                LiftKind::Slope => {
                    let mut top = towards(from, to, (run / xy_um(from, to)).min(1.));
                    top[2] = z;
                    points.push(top);
                }
                LiftKind::Spiral => {
                    if let Some(legs) = spiral(from, to, rise, self.bed.ok_or("Missing spiral bounds")?) {
                        points.extend(legs);
                    } else {
                        kind = LiftKind::Normal;
                        points.push([from[0], from[1], z]);
                    }
                }
                _ => points.push([from[0], from[1], z]),
            }
        }
        let across = [to[0], to[1], z];
        if xy && points.last() != Some(&across) {
            points.push(across);
        }
        if !xy || to[2] != z {
            points.push(to);
        }
        Ok(Transfer {
            gap,
            lift_um: z - from[2].max(to[2]),
            kind,
            points,
            wipe_count: wipe.len(),
            moves: 0..0,
        })
    }
}
fn index(gaps: &[Gap], mut route: impl FnMut(usize, Gap) -> Result<Transfer>) -> Result<TransferPlan> {
    let mut result = Vec::with_capacity(gaps.len());
    let mut offset = 0;
    let mut prev = 0;
    for (i, &g) in gaps.iter().enumerate() {
        if g.before_deposit <= prev || g.from == g.to {
            return Err("Invalid transfer endpoints or order".into());
        }
        let start = g
            .before_deposit
            .checked_add(offset)
            .ok_or("Transfer index overflow")?;
        let mut t = route(i, g)?;
        let end = start
            .checked_add(t.points.len())
            .ok_or("Transfer index overflow")?;
        t.moves = start..end;
        offset = end - g.before_deposit;
        prev = g.before_deposit;
        result.push(t);
    }
    Ok(result)
}
pub(super) fn plain(gaps: &[Gap], travel: Travel) -> Result<TransferPlan> {
    index(gaps, |_, gap| {
        let lift = travel == Travel::Lift && gap.from[..2] != gap.to[..2];
        let height = if lift {
            gap.to[2]
                .saturating_sub(gap.from[2])
                .max(0)
                .checked_add(crate::LIFT_UM)
                .ok_or("Transfer height overflow")?
        } else {
            0
        };
        Route {
            hop: HopSettings {
                height_um: height.try_into().map_err(|_| "Transfer height overflow")?,
                ..Default::default()
            },
            bed: None,
        }
        .plan(gap, &[], lift, None)
    })
}
impl Stage for Route {
    type Input = Pair<DecidedGaps, Pair<WipePaths, Vec<Crossing>>>;
    type Output = TransferPlan;
    const NAME: &'static str = "Transfers";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "On retraction · {:?} · {:.3} mm",
            self.hop.strategy,
            self.hop.height_um as f64 / 1000.
        )
    }
    fn run(&self, (gaps, inputs): &Self::Input) -> Result<Self::Output> {
        let (gaps, decisions) = &**gaps;
        let (wipes, crossings) = &**inputs;
        if gaps.len() != decisions.len()
            || !wipes.is_empty() && wipes.len() != gaps.len()
            || self.hop.strategy == HopStrategy::Auto && crossings.len() != gaps.len()
        {
            return Err("Inconsistent transfer inputs".into());
        }
        index(gaps, |i, g| {
            self.plan(
                g,
                wipes.get(i).map_or(&[], Vec::as_slice),
                decisions[i] == RetractionDecision::Retract,
                crossings.get(i).copied(),
            )
        })
    }
    fn bytes(out: &Self::Output) -> usize {
        Travel::bytes(out)
    }
}

/// Linear filament displacement, independent of deposited volume and
/// filament diameter. Distance is a positive magnitude of negative E.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WipeMove {
    pub index: usize,
    pub distance_nm: u64,
    pub length_nm: u64,
}

#[derive(Hash)]
struct Bind {
    distance_um: u32,
    /// Of pulling the filament and of priming.
    speeds_mm_s: [u32; 2],
    before_percent: u32,
    wipe_um: u32,
}
impl Stage for Bind {
    type Input = Pair<TransferPlan, Vec<RetractionDecision>>;
    type Output = RetractionPlan;
    const NAME: &'static str = "Retraction";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let [retract, prime] = self.speeds_mm_s;
        format!(
            "{:.3} mm at {retract} mm/s · back at {prime} mm/s · {}% before wipe",
            self.distance_um as f64 / 1000.,
            self.before_percent
        )
    }
    fn run(&self, (plan, choices): &Self::Input) -> Result<RetractionPlan> {
        if self.before_percent > 100 || self.speeds_mm_s.contains(&0) || plan.len() != choices.len() {
            return Err("Invalid retraction inputs".into());
        }
        materialize(
            plan,
            choices,
            self.distance_um,
            self.speeds_mm_s,
            self.before_percent,
            self.wipe_um,
        )
    }
    fn bytes(out: &RetractionPlan) -> usize {
        RetractionSettings::bytes(out)
    }
}

pub(crate) fn materialize(
    plan: &[Transfer],
    choices: &[RetractionDecision],
    distance: u32,
    [retract, prime]: [u32; 2],
    before: u32,
    wipe_um: u32,
) -> Result<RetractionPlan> {
    let mut events = vec![];
    let mut wipes = vec![];
    let mut skipped = vec![];
    let mut event = |before_move, delta_um: i64| {
        if delta_um != 0 {
            events.push(crate::FilamentMove {
                before_move,
                delta_nm: delta_um * 1000,
                speed_mm_s: if delta_um < 0 { retract } else { prime },
            });
        }
    };
    for (t, choice) in plan.iter().zip(choices) {
        match choice {
            RetractionDecision::Direct | RetractionDecision::TopLink => continue,
            RetractionDecision::Infill => {
                skipped.push(t.moves.start);
                continue;
            }
            RetractionDecision::Retract => {}
        }
        let total = i64::from(distance);
        let pre = if t.wipe_count > 0 {
            total * i64::from(before) / 100
        } else {
            0
        };
        event(t.moves.start, -pre);
        let mut used = pre;
        let mut from = t.gap.from;
        let mut length = 0.;
        for (i, &to) in t.wipe().iter().enumerate() {
            let d = xy_um(from, to);
            length += d;
            // Allocate cumulatively, keeping a 5% stationary finish and
            // leaving unused distance for a short stroke at the same stop.
            let fraction = (length / f64::from(wipe_um)).min(1.);
            let target =
                pre + (((total - pre) as f64 * 0.95 * fraction).round() as i64).min(total - pre - 1);
            let delta = target - used;
            if delta > 0 {
                wipes.push(WipeMove {
                    index: t.moves.start + i,
                    distance_nm: delta as u64 * 1000,
                    length_nm: (d * 1000.).floor() as u64,
                });
                used = target;
            }
            from = to;
        }
        event(t.moves.start + t.wipe_count, used - total);
        event(t.moves.end, total);
    }
    Ok(RetractionPlan::new(events, skipped, wipes))
}

#[derive(Hash)]
pub(crate) struct LimitWipe {
    speed_mm_s: u32,
}
impl Stage for LimitWipe {
    type Input = Pair<SpeedPlan, Vec<WipeMove>>;
    type Output = SpeedPlan;
    const NAME: &'static str = "Wipe limits";
    fn settings(&self) -> String {
        format!("Coordinated E ≤ {} mm/s", self.speed_mm_s)
    }
    fn run(&self, (rates, wipes): &Self::Input) -> Result<SpeedPlan> {
        let mut out = (**rates).clone();
        for w in wipes.iter() {
            let rate = out.get_mut(w.index).ok_or("Missing wipe motion")?;
            let cap = f64::from(self.speed_mm_s) * w.length_nm as f64 / w.distance_nm as f64;
            rate.actual_mm_s = rate.actual_mm_s.min(cap);
        }
        Ok(out)
    }
    fn bytes(out: &SpeedPlan) -> usize {
        crate::SpeedSettings::bytes(out)
    }
}

pub struct TransferBranch {
    pub decisions: Port<Vec<RetractionDecision>>,
    pub crossings: Option<Port<Vec<Crossing>>>,
    pub wipes: Option<Port<WipePaths>>,
    pub routes: Port<TransferPlan>,
    pub retraction: Port<RetractionPlan>,
    /// Where the moves are, if they are those of Studio's own algorithms.
    pub(crate) grounds: Option<Port<Vec<Artifact<crate::native::Grounds>>>>,
}
fn placed<T: pipeline::Data>(
    placements: &Port<Vec<Placement>>,
    layers: Vec<Port<crate::LayerStack<T>>>,
) -> Port<crate::PlacedLayers<T>> {
    if layers.is_empty() {
        Port::source(
            "No local checks",
            Artifact::new((Artifact::default(), Artifact::default())),
        )
    } else {
        placements.zip(&Port::gather(layers))
    }
}
impl Planning {
    pub(crate) fn coordinated_wipe(&self) -> bool {
        self.travel == Travel::Direct
            && self.machine.retraction.distance_um > 0
            && self.wipe.enabled
            && self.wipe.distance_um > 0
            && self.wipe.before_percent < 100
    }
}
impl TransferBranch {
    /// Studio's own moves, which come all at once.
    pub(crate) fn native(travels: &crate::native::Travels) -> Self {
        let moves = &travels.moves;
        Self {
            decisions: moves.select("Retract gaps", |m| &m.decisions),
            crossings: None,
            wipes: None,
            routes: moves.select("Transfers", |m| &m.routes),
            retraction: moves.select("Retraction", |m| &m.retraction),
            grounds: Some(travels.grounds.clone()),
        }
    }

    pub(crate) fn build(
        p: Planning,
        bed: [f32; 2],
        branches: &[Branch],
        placements: &Port<Vec<Placement>>,
        deposits: &Port<DepositPlan>,
        gaps: &Port<Vec<Gap>>,
    ) -> Option<Self> {
        let r = p.machine.retraction;
        let wipe = p.coordinated_wipe();
        if p.travel != Travel::Direct || r.distance_um == 0 || (!wipe && p.hop.height_um == 0) {
            return None;
        }
        let links = placed(
            placements,
            branches
                .iter()
                .filter_map(|b| b.infill_links.as_ref().map(LayerPort::all))
                .collect(),
        );
        let decisions = gaps.zip(&links).then(Rules::from(r));
        let wipes = wipe.then(|| {
            deposits.zip(&decisions).then(Wipe {
                distance_um: p.wipe.distance_um,
            })
        });
        let paths = wipes
            .clone()
            .unwrap_or_else(|| Port::source("No wipe", Artifact::default()));
        let hop = p.hop.effective();
        let decided = gaps.zip(&decisions);
        let crossings = (hop.strategy == HopStrategy::Auto).then(|| {
            let areas = placed(
                placements,
                branches
                    .iter()
                    .map(|b| b.hop_areas.as_ref().expect("Auto lift requires hop areas").all())
                    .collect(),
            );
            decided.zip(&areas).then(Crossings {
                height_um: hop.height_um,
            })
        });
        let checks = crossings
            .clone()
            .unwrap_or_else(|| Port::source("No crossings", Artifact::default()));
        let bed = matches!(hop.strategy, HopStrategy::Spiral | HopStrategy::Auto)
            .then(|| bed.map(|mm| (f64::from(mm) * 1000.).round() as i64));
        let routes = decided.zip(&paths.zip(&checks)).then(Route { hop, bed });
        let retraction = routes.zip(&decisions).then(Bind {
            distance_um: r.distance_um,
            speeds_mm_s: [r.speed_mm_s, r.deretract_speed()],
            before_percent: if wipe { p.wipe.before_percent } else { 0 },
            wipe_um: if wipe { p.wipe.distance_um } else { 0 },
        });
        Some(Self {
            decisions,
            crossings,
            wipes,
            routes,
            retraction,
            grounds: None,
        })
    }
}
pub(crate) fn speed(
    p: Planning,
    speed: &Port<SpeedPlan>,
    retract: &Port<RetractionPlan>,
) -> Port<SpeedPlan> {
    let mut speed_mm_s = p.machine.retraction.speed_mm_s;
    if let Some(c) = p.profile.controller {
        speed_mm_s = speed_mm_s.min(c.e_velocity_mm_s);
    }
    speed
        .zip(&retract.select("Wipe amounts", |r| &r.wipes))
        .then(LimitWipe { speed_mm_s })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerSchedule, LayerStack, Ring};

    fn rect(x: i64, y: i64, right: i64, top: i64) -> Ring {
        vec![[x, y], [right, y], [right, top], [x, top]]
    }

    #[test]
    fn lift_distinguishes_a_short_overhang_crossing_from_a_point_touch() {
        let hazard = [vec![[0, 1000], [100, 940], [100, 1200], [0, 1200]]];
        let start = [1, 0];
        let end = [1, 1000];
        assert!(geometry::intersects(&hazard, [start, end]).unwrap());
        assert!(geometry::intersects(&hazard, [end, start]).unwrap());
        assert!(!geometry::intersects(&hazard, [start, [1, 999]]).unwrap());
        assert!(!geometry::intersects(&hazard, [start, [0, 1000]]).unwrap());
    }

    #[test]
    fn only_a_complete_loop_with_a_supported_seam_can_wipe_forward() {
        use crate::{Fill, MoveKind};
        let run = |kind, seam, first, looped| {
            let last = [0, seam, 200];
            let to = [7000, 4000, 200];
            let mut deposits = [
                [1000, 0, 200],
                [1000, 4000, 200],
                [0, 4000, 200],
                last,
                [7200, 4000, 200],
            ]
            .map(|to| crate::Move {
                to,
                kind,
                width_um: 420,
                height_um: 200,
                object: mesh::ObjectId(1),
                layer: LayerId(0),
            })
            .to_vec();
            let next = deposits.pop().unwrap();
            if matches!(kind, MoveKind::Line(_)) {
                deposits[3].width_um = 460;
            }
            let mut plan = DepositPlan {
                start: Some([0, 0, 200]),
                deposits,
                gaps: Artifact::new(vec![Gap {
                    before_deposit: 4,
                    from: last,
                    to,
                    fill_pair: None,
                    top_link: false,
                }]),
                ..Default::default()
            };
            plan.record_extrusion(first, looped);
            plan.deposits.push(next);
            plan.record_extrusion(4, false);
            let paths = Wipe { distance_um: 2000 }
                .run(&(
                    Artifact::new(plan),
                    Artifact::new(vec![RetractionDecision::Retract]),
                ))
                .unwrap();
            paths.into_iter().next().unwrap()
        };
        for kind in [
            MoveKind::Wall { depth: 0 },
            MoveKind::Line(Fill::Gap),
            MoveKind::Line(Fill::ThinWall),
        ] {
            // The clipped opening leads directly from the tip to the
            // second point, even when the tail has a different width.
            assert_eq!(run(kind, 60, 0, true), [[1000, 0, 200], [1000, 998, 200]]);
            assert_eq!(run(kind, 0, 0, true), [[1000, 0, 200], [1000, 1000, 200]]);
            // At the cap boundary use the reverse path. Same for an
            // open stroke or a second loop with no intermediate gap.
            assert_eq!(run(kind, 210, 0, true), [[0, 2210, 200]]);
            assert_eq!(run(kind, 60, 0, false), [[0, 2060, 200]]);
            assert_eq!(run(kind, 60, 1, true), [[0, 2060, 200]]);
        }
        assert_eq!(
            run(MoveKind::Line(Fill::Solid), 60, 0, false),
            [[0, 2060, 200]]
        );
    }

    #[test]
    fn wipe_stops_at_the_latest_extrusion_boundary_even_when_paths_touch() {
        let run = |fill, split_at, width, looped| {
            let from = [2000, 0, 200];
            let to = [6000, 0, 200];
            let mut plan = DepositPlan {
                start: Some([0, 0, 200]),
                gaps: Artifact::new(vec![Gap {
                    before_deposit: 3,
                    from,
                    to,
                    fill_pair: None,
                    top_link: false,
                }]),
                ..Default::default()
            };
            let edge = |x, width_um| crate::Move {
                to: [x, 0, 200],
                kind: crate::MoveKind::Line(fill),
                width_um,
                height_um: 200,
                object: mesh::ObjectId(1),
                layer: LayerId(0),
            };
            let edges = [edge(1000, 420), edge(1550, width), edge(2000, width)];
            if split_at > 0 {
                plan.deposits.extend_from_slice(&edges[..split_at]);
                plan.record_extrusion(0, false);
            }
            plan.deposits.extend_from_slice(&edges[split_at..]);
            plan.record_extrusion(split_at, looped);
            plan.deposits.push(edge(7000, 420));
            plan.record_extrusion(3, false);
            let mut paths = Wipe { distance_um: 2000 }
                .run(&(
                    Artifact::new(plan),
                    Artifact::new(vec![RetractionDecision::Retract]),
                ))
                .unwrap();
            paths.pop().unwrap()
        };
        use crate::Fill;
        let suffix = [[1550, 0, 200], [1000, 0, 200]];
        let full = [[1550, 0, 200], [1000, 0, 200], [0, 0, 200]];
        for fill in [Fill::Gap, Fill::ThinWall, Fill::Solid, Fill::FloatingShell] {
            assert_eq!(run(fill, 0, 350, false), suffix);
        }
        // Adjacent independent paths can share both the role and width.
        assert_eq!(run(Fill::Gap, 1, 420, false), suffix);
        assert_eq!(run(Fill::Gap, 0, 420, false), full);
        // Original loops stay a single entity across width changes.
        assert_eq!(run(Fill::Gap, 0, 350, true), full);
    }

    #[test]
    fn top_wipe_reverses_only_supported_links_in_one_uninterrupted_pass() {
        use crate::{Fill, Move, MoveKind};
        use RetractionDecision::{Direct, Retract};
        let run = |first, prior, spacing, width, distance_um| {
            let at = |x, y| [x, y, 200];
            let endpoints = [
                at(1000, 0),
                at(0, spacing),
                at(1000, 2 * spacing),
                at(7100, 0),
            ];
            let entries = [at(0, 0), at(1000, spacing), at(0, 2 * spacing), at(7000, 0)];
            let mut plan = DepositPlan {
                start: Some(entries[0]),
                gaps: Artifact::new(
                    (1..4)
                        .map(|i| Gap {
                            before_deposit: i,
                            from: endpoints[i - 1],
                            to: entries[i],
                            fill_pair: None,
                            top_link: false,
                        })
                        .collect(),
                ),
                ..Default::default()
            };
            for (i, to) in endpoints.into_iter().enumerate() {
                plan.deposits.push(Move {
                    to,
                    kind: MoveKind::Line(Fill::Top),
                    width_um: if i == 1 { width } else { 420 },
                    height_um: 200,
                    object: mesh::ObjectId(1),
                    layer: LayerId(0),
                });
                plan.record_extrusion(i, false);
            }
            if let Some(start) = first {
                plan.top_passes.push(start..3);
            }
            Wipe { distance_um }
                .run(&(
                    Artifact::new(plan),
                    Artifact::new(vec![Direct, prior, Retract]),
                ))
                .unwrap()
                .pop()
                .unwrap()
        };
        let points = [
            [0, 760, 200],
            [0, 380, 200],
            [1000, 380, 200],
            [1000, 0, 200],
            [560, 0, 200],
        ];
        assert_eq!(run(Some(0), Direct, 380, 420, 3200), points);
        assert_eq!(run(Some(1), Direct, 380, 420, 3200), points[..3]);
        assert_eq!(
            run(Some(0), Direct, 380, 420, 1200),
            [[0, 760, 200], [0, 560, 200]]
        );
        for (start, prior, width) in [
            (None, Direct, 420),
            (Some(2), Direct, 420),
            (Some(0), Retract, 420),
            (Some(0), Direct, 430),
        ] {
            assert_eq!(run(start, prior, 380, width, 3200), points[..1]);
        }
        // A short, direct transfer can still cross exposed air.
        assert_eq!(run(Some(0), Direct, 550, 420, 3200), [[0, 1100, 200]]);
    }

    #[test]
    fn staggered_rows_must_overlap_along_the_actual_zero_flow_link() {
        let link = Gap {
            before_deposit: 1,
            from: [1000, 0, 200],
            to: [1200, 375, 200],
            fill_pair: None,
            top_link: false,
        };
        assert!(xy_um(link.from, link.to) > 420.);
        // The second row extends over the first end cap. Sending it
        // away from the cap would leave the middle of the link bare.
        let entry = [0, 0, 200];
        assert!(covered_top_link(entry, &link, [0, 375, 200], 420));
        assert!(!covered_top_link(entry, &link, [2200, 375, 200], 420));
        assert!(!covered_top_link(entry, &link, [0, 375, 400], 420));
    }

    #[test]
    fn auto_expands_support_then_opens_only_the_residual() {
        let prev = vec![rect(0, 0, 1000, 2000)];
        let ledge = |width: i64| vec![rect(0, 0, 1000 + width, 2000)];
        // 420 µm line: 126 µm overlap plus two 42 µm erosion fronts.
        for width in [126, 127, 209, 210] {
            assert!(overhangs(&ledge(width), &prev, 420).unwrap().is_empty());
        }
        assert_eq!(
            overhangs(&ledge(211), &prev, 420).unwrap(),
            [rect(1126, 0, 1211, 2000)]
        );
        assert!(overhangs(&ledge(211), &prev, 450).unwrap().is_empty());
        assert_eq!(
            overhangs(&ledge(211), &prev, 0).unwrap(),
            [rect(1000, 0, 1211, 2000)]
        );
        // Expanding the material contracts a hole. A detached thin sliver
        // is removed even when the previous layer has no nearby material.
        let mut hole = rect(200, 200, 800, 1800);
        hole.reverse();
        let now = vec![prev[0].clone(), rect(2000, 0, 2083, 2000)];
        assert_eq!(
            overhangs(&now, &vec![prev[0].clone(), hole], 420).unwrap(),
            [rect(326, 326, 674, 1674)]
        );
        assert_eq!(overhangs(&now, &vec![], 420).unwrap(), prev);
    }

    fn hazards(ring: Ring, z: u64) -> HazardLayers {
        let stack = LayerStack::new(
            LayerSchedule::new(vec![200, z]).unwrap(),
            vec![Artifact::default(), Artifact::new(vec![ring])],
        )
        .unwrap();
        (
            Artifact::new(vec![Placement::new(mesh::ObjectId(1), [3., 2.])]),
            Artifact::new(vec![Artifact::new(stack)]),
        )
    }

    const GAP: Gap = Gap {
        before_deposit: 1,
        from: [5000, 5000, 800],
        to: [17000, 5000, 800],
        fill_pair: None,
        top_link: false,
    };

    #[test]
    fn auto_checks_only_the_rising_prefix_and_last_400_um_in_plate_space() {
        let run = 400. / SLOPE.tan();
        let hit = |x, z| crossing(&hazards(rect(x, 2900, x + 100, 3100), z), GAP, run).unwrap();
        // At 3° the rise ends 7632 µm from departure (local X = 9632).
        assert_eq!(hit(9600, 800), Crossing::Overhang);
        assert_eq!(hit(9640, 800), Crossing::Clear);
        assert_eq!(hit(5000, 400), Crossing::Overhang);
        assert_eq!(hit(5000, 399), Crossing::Clear);
        assert_eq!(hit(5000, 801), Crossing::Clear);
        let short = Gap {
            to: [7500, 5000, 800],
            ..GAP
        };
        let areas = hazards(rect(5000, 2900, 6000, 3100), 800);
        assert_eq!(crossing(&areas, short, run).unwrap(), Crossing::Clear);
    }

    #[test]
    fn auto_selects_before_wipe_but_builds_both_kinds_from_the_wipe_endpoint() {
        let inputs = Artifact::new((
            Artifact::new(vec![GAP]),
            Artifact::new(vec![RetractionDecision::Retract]),
        ));
        let route = Route {
            hop: HopSettings {
                height_um: 400,
                strategy: HopStrategy::Auto,
                ..Default::default()
            },
            bed: Some([20000; 2]),
        };
        let wipe = [5000, 7000, 800];
        let after = Gap { from: wipe, ..GAP };
        for (ring, pre, post, kind) in [
            (
                rect(5000, 2900, 6000, 3100),
                Crossing::Overhang,
                Crossing::Clear,
                LiftKind::Spiral,
            ),
            (
                rect(5000, 4200, 6000, 4600),
                Crossing::Clear,
                Crossing::Overhang,
                LiftKind::Slope,
            ),
        ] {
            let areas = Artifact::new(hazards(ring, 800));
            assert_eq!(crossing(&areas, after, 400. / SLOPE.tan()).unwrap(), post);
            let checks = Crossings { height_um: 400 }
                .run(&(inputs.clone(), areas))
                .unwrap();
            assert_eq!(checks, [pre]);
            let paths = Artifact::new(vec![vec![wipe]]);
            let routes = route
                .run(&(inputs.clone(), Artifact::new((paths, Artifact::new(checks)))))
                .unwrap();
            let t = &routes[0];
            assert_eq!(t.kind, kind);
            assert_eq!(t.wipe(), &[wipe]);
            assert_eq!(t.points.last(), Some(&GAP.to));
            if kind == LiftKind::Spiral {
                assert_eq!(t.points[SPIRAL_LEGS], [wipe[0], wipe[1], 1200]);
            } else {
                assert_eq!(t.points[1], [12529, 5745, 1200]);
            }
        }
    }

    #[test]
    fn spiral_stays_on_bed_or_falls_back_to_vertical_clearance() {
        let route = Route {
            hop: HopSettings {
                height_um: 400,
                strategy: HopStrategy::Spiral,
                ..Default::default()
            },
            bed: Some([10_000; 2]),
        };
        let gap = Gap {
            before_deposit: 1,
            from: [100, 100, 200],
            to: [9000, 100, 200],
            fill_pair: None,
            top_link: false,
        };
        let edge = route.plan(gap, &[], true, None).unwrap();
        assert_eq!(edge.kind, LiftKind::Normal);
        assert_eq!(edge.points, [[100, 100, 600], [9000, 100, 600], gap.to]);

        let auto = Route {
            hop: HopSettings {
                strategy: HopStrategy::Auto,
                ..route.hop
            },
            bed: route.bed,
        };
        let before_wipe = Gap {
            from: [2100, 100, 200],
            ..gap
        };
        let turn = auto
            .plan(before_wipe, &[], true, Some(Crossing::Overhang))
            .unwrap();
        assert_eq!(turn.kind, LiftKind::Spiral);
        let wiped = auto
            .plan(before_wipe, &[gap.from], true, Some(Crossing::Overhang))
            .unwrap();
        assert_eq!(wiped.kind, LiftKind::Normal);
        assert_eq!(wiped.points[1..], edge.points);

        let near_top = Gap {
            from: [3000, 9900, 200],
            to: [9000, 9900, 200],
            ..gap
        };
        let turn = route.plan(near_top, &[], true, None).unwrap();
        assert_eq!(turn.kind, LiftKind::Spiral);
        assert!(
            turn.waypoints()
                .all(|p| p[..2].iter().all(|x| (0..=10_000).contains(x)))
        );
        assert_eq!(turn.points[SPIRAL_LEGS - 1], [3000, 9900, 600]);
        assert_eq!(turn.points.last(), Some(&near_top.to));
    }
}
