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
    /// Zero means no upper cutoff.
    pub below_um: u32,
}

impl HopSettings {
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
    fn settings(&self) -> String {
        format!(
            "Original endpoints · minimum {:.3} mm · layer change {}",
            self.threshold_um as f64 / 1000.,
            self.layer_change
        )
    }
    fn run(&self, (gaps, local): &Self::Input) -> Result<Self::Output> {
        let lookup = crate::placed_layers(local)?;
        gaps.iter()
            .map(|g| self.decide(g, || crate::retraction::eligible(g, &lookup)))
            .collect()
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<RetractionDecision>()
    }
}

/// Backtrack over a contiguous suffix of the last printed stroke. Never
/// cross the previous gap, a change of object, layer or extrusion role.
pub type WipePaths = Vec<Vec<Position>>;
#[derive(Hash)]
struct Wipe {
    distance_um: u32,
}
impl Stage for Wipe {
    type Input = Pair<DepositPlan, Vec<RetractionDecision>>;
    type Output = WipePaths;
    const NAME: &'static str = "Wipe paths";
    fn settings(&self) -> String {
        format!(
            "Retrace up to {:.3} mm of fresh material",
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
        let mut origin = plan.start.ok_or("Missing initial deposit")?;
        for (g, decision) in plan.gaps.iter().zip(choices.iter()) {
            let mut path = vec![];
            if *decision == RetractionDecision::Retract {
                let mut left = f64::from(self.distance_um);
                let mut from = g.from;
                let last = plan.deposits[g.before_deposit - 1];
                for i in (first..g.before_deposit).rev() {
                    let m = plan.deposits[i];
                    if (m.object, m.layer, m.kind) != (last.object, last.layer, last.kind) || m.to != from {
                        break;
                    }
                    let to = if i == first {
                        origin
                    } else {
                        plan.deposits[i - 1].to
                    };
                    let len = xy_um(from, to);
                    if len == 0. || to[2] != from[2] {
                        break;
                    }
                    let end = if len <= left {
                        to
                    } else {
                        towards(from, to, left / len)
                    };
                    if end == from {
                        break;
                    }
                    path.push(end);
                    left -= len;
                    if left < 1. {
                        break;
                    }
                    from = to;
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

/// Only Auto needs overhang geometry. Keep both inputs in object space
/// and use the process width independently of the resolved bead widths.
pub(crate) fn areas(p: Planning, regions: &LayerPort<Regions>) -> Option<LayerPort<Regions>> {
    (p.travel == Travel::Direct
        && p.hop.height_um > 0
        && p.hop.strategy == HopStrategy::Auto
        && p.machine.retraction.distance_um > 0)
        .then(|| {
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
        let enabled = lift
            && xy
            && h.height_um != 0
            && from[2] >= i64::from(h.above_um)
            && (h.below_um == 0 || from[2] <= i64::from(h.below_um));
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
    pub distance_um: u32,
    pub length_nm: u64,
}

#[derive(Hash)]
struct Bind {
    distance_um: u32,
    speed_mm_s: u32,
    before_percent: u32,
    wipe_um: u32,
}
impl Stage for Bind {
    type Input = Pair<TransferPlan, Vec<RetractionDecision>>;
    type Output = RetractionPlan;
    const NAME: &'static str = "Retraction";
    fn settings(&self) -> String {
        format!(
            "{:.3} mm at {} mm/s · {}% before wipe",
            self.distance_um as f64 / 1000.,
            self.speed_mm_s,
            self.before_percent
        )
    }
    fn run(&self, (plan, choices): &Self::Input) -> Result<RetractionPlan> {
        if self.before_percent > 100 || self.speed_mm_s == 0 || plan.len() != choices.len() {
            return Err("Invalid retraction inputs".into());
        }
        materialize(
            plan,
            choices,
            self.distance_um,
            self.speed_mm_s,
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
    speed: u32,
    before: u32,
    wipe_um: u32,
) -> Result<RetractionPlan> {
    let mut events = vec![];
    let mut wipes = vec![];
    let mut skipped = vec![];
    let mut event = |before_move, delta_um| {
        if delta_um != 0 {
            events.push(crate::FilamentMove {
                before_move,
                delta_um,
                speed_mm_s: speed,
            });
        }
    };
    for (t, choice) in plan.iter().zip(choices) {
        match choice {
            RetractionDecision::Direct => continue,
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
                    distance_um: delta as u32,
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
            let cap = f64::from(self.speed_mm_s) * w.length_nm as f64 / (1000. * f64::from(w.distance_um));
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
            speed_mm_s: r.speed_mm_s,
            before_percent: if wipe { p.wipe.before_percent } else { 0 },
            wipe_um: if wipe { p.wipe.distance_um } else { 0 },
        });
        Some(Self {
            decisions,
            crossings,
            wipes,
            routes,
            retraction,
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
