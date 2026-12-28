//! Group parsed G1 instructions by positive spatial extrusion. This avoids
//! relying on command indices, the filament side table or preview line maps.
use super::inside::{Fault, Ground};
use super::{Checks, Issue, Sample, SampleKind, Severity, body::Body};
use crate::native::{Grounds, Start, one_by_one};
use crate::{
    DepositPlan, Gap, HopSettings, HopStrategy, LiftKind, Placement, Planning, Position,
    RetractionDecision, RetractionSettings, TransferPlan, WipeSettings, machine::xy_um,
};
use pipeline::{Artifact, LayerId, Result, Stage};
use studio::extrusion::Role;

#[derive(Default, Hash)]
pub struct TransferAudit {
    pub gaps: usize,
    pub pairs: usize,
    pub wipes: usize,
    pub loop_wipes: usize,
    pub normal: usize,
    pub slopes: usize,
    pub spirals: usize,
    /// Long ways that Studio goes with the filament under pressure.
    pub direct: usize,
    pub issues: Vec<Issue>,
}

#[derive(Hash)]
pub(super) struct Audit {
    retract: RetractionSettings,
    hop: HopSettings,
    wipe: Option<WipeSettings>,
    /// Studio's own moves are not derived again, but have to be safe. For that the strategy of
    /// lifts and the wipe make no difference, so that the settings above are without them.
    native: bool,
    /// With `reduce_infill_retraction`: how close to walls the nozzle does not go far without a
    /// retraction, in micrometres.
    beside_um: Option<u32>,
    /// There are several objects, and each is finished before the next begins.
    one_by_one: bool,
    /// Where the nozzle may go after the last path, if Studio wrote the way.
    departure: Option<[Position; 2]>,
    /// Where the bed starts for the machine.
    origin_um: crate::Point,
}
impl Audit {
    pub(super) fn new(p: &Planning, native: bool, objects: usize, bed_um: Option<[i64; 2]>) -> Self {
        let [x, y] = p.job.firmware.origin_um;
        let hop = p.hop.effective();
        let high = |[w, d]: [i64; 2]| [x + w, y + d, p.profile.build_height_um.into()];
        Self {
            native,
            beside_um: (native && p.reduce_infill_retraction).then(|| p.wall_proximity_um()),
            one_by_one: one_by_one(p.sequence, objects),
            departure: bed_um.map(|bed| [[x, y, 0], high(bed)]),
            origin_um: [x, y],
            retract: p.machine.retraction,
            hop: if native { HopSettings { strategy: HopStrategy::default(), ..hop } } else { hop },
            wipe: (!native && p.coordinated_wipe()).then_some(p.wipe),
        }
    }
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);
type Moves = Pair<Pair<Body, DepositPlan>, Pair<Vec<RetractionDecision>, TransferPlan>>;
impl Stage for Audit {
    /// The second are Studio's strands, one for each deposit, and after how many moves the nozzle
    /// has gone above another object that is printed next. The last are what the objects have.
    type Input = Pair<Moves, Pair<Pair<Vec<(Start, Role)>, Vec<usize>>, Pair<Vec<Placement>, Vec<Artifact<Grounds>>>>>;
    type Output = TransferAudit;
    const NAME: &'static str = "Check travel";
    const VERSION: u32 = 21;
    fn settings(&self) -> String {
        "Replayed gaps · loop and open wipes · lift clearance · signed E balance".into()
    }
    fn bytes(out: &TransferAudit) -> usize {
        size_of::<TransferAudit>() + out.issues.capacity() * size_of::<Issue>()
    }
    fn run(&self, (moves, paths): &Self::Input) -> Result<TransferAudit> {
        let (studio, objects) = &**paths;
        let (starts, arrivals) = &**studio;
        let brims = crate::native::from_machine(self.origin_um);
        let mut areas = Areas { placements: &objects.0, grounds: &objects.1, brims, last: None };
        let (data, routes) = &**moves;
        let (body, plan) = &**data;
        let (choices, routes) = &**routes;
        let mut audit = TransferAudit::default();
        if body.blocked() {
            return Ok(audit);
        }
        let mut errors = Checks::default();
        let filled: Vec<_> = routes.iter().map(|t| t.gap).collect();
        let gaps = if self.native { &filled } else { &*plan.gaps };
        let printed = Printed { plan, gaps, starts };
        if !printed.fills_gaps() || self.native && starts.len() != plan.deposits.len() {
            errors.note(0, Severity::Error, "Transfers do not fill the gaps of the plan");
        }
        let mut count = 0;
        let mut pending: Vec<(usize, Sample)> = vec![];
        let mut last = None;
        let mut line = 0;
        for action in body.actions() {
            let s = action.sample;
            line = action.line;
            let deposits = match s.kind {
                SampleKind::Spatial => s.delta_nm.is_some_and(|e| e > 0),
                // Not while the filament is retracted, nor on the planned way to a path.
                SampleKind::Faint => {
                    let pulled = pending.iter().filter_map(|(_, s)| s.delta_nm).sum::<i64>();
                    let goes = |s: &Sample| !matches!(s.kind, SampleKind::Still | SampleKind::Filament);
                    let legs = pending.iter().filter(|(_, s)| goes(s)).count();
                    let way = gaps.get(audit.gaps).filter(|gap| gap.before_deposit == count);
                    let arrived = way.is_none() || routes.get(audit.gaps).is_none_or(|t| legs >= t.points.len());
                    self.native && arrived && pulled.abs() <= E_STEP_NM * 64
                }
                _ => false,
            };
            if !deposits {
                pending.push((line, s));
                continue;
            }
            // Only the order of the commands says what these are for.
            let moves = |pending: &[(usize, Sample)]| {
                pending.iter().any(|(_, s)| !self.native || !matches!(s.kind, SampleKind::Still))
            };
            let index = count;
            count += 1;
            let start = last.replace(s.xyz_nm).flatten();
            if gaps.get(audit.gaps).is_none_or(|g| g.before_deposit != index) {
                if moves(&pending) {
                    errors.note(line, Severity::Error, "Unexpected motion within a stroke");
                }
                pending.clear();
                continue;
            };
            let k = audit.gaps;
            audit.gaps += 1;
            let (Some(t), Some(&choice), Some(start)) = (routes.get(k), choices.get(k), start) else {
                errors.note(line, Severity::Error, "Missing transfer or departure");
                pending.clear();
                continue;
            };
            let observed = ObservedGap {
                body,
                printed,
                choices,
                k,
                start,
                line,
                motion: &pending,
                arrival: arrivals.iter().find_map(|&at| {
                    let legs = at.checked_sub(t.moves.start)?;
                    (1..=t.moves.len()).contains(&legs).then_some(legs)
                }),
            };
            if self.native {
                self.check_native_gap(&observed, t, choice, &mut areas, &mut audit, &mut errors)?;
            } else {
                self.check_gap(observed, t, choice, &mut audit, &mut errors);
            }
            pending.clear();
        }
        if pending.iter().any(|(_, s)| !self.native || !matches!(s.kind, SampleKind::Still))
            || audit.gaps != gaps.len()
            || audit.gaps != routes.len()
            || count != plan.deposits.len()
        {
            errors.note(line, Severity::Error, "Incomplete travel audit");
        }
        self.check_departure(body, printed, last.flatten(), &mut errors);
        audit.issues = errors.issues;
        Ok(audit)
    }
}

/// What is printed, and the gaps in between that the transfers fill.
#[derive(Clone, Copy)]
struct Printed<'a> {
    plan: &'a DepositPlan,
    gaps: &'a [Gap],
    /// Empty if the plan is not Studio's.
    starts: &'a [(Start, Role)],
}

impl Printed<'_> {
    /// Whether transfers have the gaps of the plan in their order. Studio can also leave the end
    /// of a path and come back to the same micrometre, which is no gap of the plan. It only does
    /// so where another path starts.
    fn fills_gaps(self) -> bool {
        let Self { plan, gaps, starts } = self;
        let mut planned = plan.gaps.iter().peekable();
        let fits = |gap: &Gap| {
            planned.next_if_eq(&gap).is_some() || {
                let end = gap.before_deposit.checked_sub(1).and_then(|last| plan.deposits.get(last));
                gap.from == gap.to
                    && end.is_some_and(|last| last.to == gap.from)
                    && starts.get(gap.before_deposit).is_some_and(|&(start, _)| start != Start::On)
            }
        };
        let ordered = gaps.is_sorted_by(|a, b| a.before_deposit < b.before_deposit);
        ordered && gaps.iter().all(fits) && planned.next().is_none()
    }

    /// The deposit after a gap. The one after the last gap ends the print.
    fn after(self, k: usize) -> usize {
        self.gaps.get(k).map_or(self.plan.deposits.len(), |gap| gap.before_deposit)
    }

    /// The deposits of the loop that ends before a gap, also if the nozzle jumps within it.
    fn loop_before(self, k: usize) -> Option<std::ops::Range<usize>> {
        let end = self.after(k);
        self.plan.loop_ending_at(end)?;
        let over = self.starts.get(end).is_none_or(|&(start, _)| start != Start::Jump);
        let start = self.starts.get(..end)?.iter().rposition(|&(start, _)| start == Start::Stroke)?;
        over.then_some(start..end)
    }
}

/// Rebuild the eligible stroke from deposits, independently of the
/// planner's wipe path. A small end-to-start distance alone never makes
/// a stroke a loop. Opening a seam can only skip within the start cap.
struct Stroke<'a> {
    moves: &'a [crate::Move],
    origin: crate::Position,
    forward: bool,
    /// Reverse legs before the last row, derived from prior direct moves.
    links: Vec<[crate::Position; 2]>,
}
impl<'a> Stroke<'a> {
    fn before(
        plan: &'a DepositPlan,
        k: usize,
        choices: &[RetractionDecision],
        count: usize,
    ) -> Option<Self> {
        let gap = plan.gaps.get(k)?;
        let end = gap.before_deposit;
        let (first, start) = if k == 0 {
            (0, plan.start?)
        } else {
            let prev = plan.gaps.get(k - 1)?;
            (prev.before_deposit, prev.to)
        };
        let loop_start = plan.loop_ending_at(end);
        let begin = first
            .max(loop_start.unwrap_or(first))
            .max(plan.extrusion_before(end)?);
        let origin = if begin == first {
            start
        } else {
            plan.deposits.get(begin - 1)?.to
        };
        let moves = plan.deposits.get(begin..end)?;
        let head = moves.first()?;
        let delta2 = (0..2)
            .map(|i| i128::from(origin[i] - gap.from[i]).pow(2))
            .sum::<i128>();
        let forward = loop_start == Some(first)
            && begin == first
            && (head.kind.is_wall() || head.kind == crate::MoveKind::Line(crate::Fill::Gap))
            && origin[2] == gap.from[2]
            && head.to != gap.from
            && delta2 * 4 < i128::from(head.width_um).pow(2);
        let mut links = Vec::new();
        if count > moves.len() {
            let start = plan.top_pass_before(end)?;
            if head.kind != crate::MoveKind::Line(crate::Fill::Top)
                || moves.len() != 1
                || begin != first
                || forward
            {
                return None;
            }
            // Verify each earlier row individually. An interrupted or
            // unsupported transition ends the permissible history.
            for offset in 1..=count / 2 {
                let row = first.checked_sub(offset)?;
                let k = k.checked_sub(offset)?;
                let prior = plan.deposits.get(row)?;
                let link = plan.gaps.get(k)?;
                let entry = if row == 0 {
                    plan.start?
                } else {
                    plan.gaps
                        .get(k.checked_sub(1)?)
                        .filter(|g| g.before_deposit == row)?
                        .to
                };
                if row < start
                    || link.before_deposit != row + 1
                    || link.from != prior.to
                    || choices.get(k) != Some(&RetractionDecision::Direct)
                    || (prior.kind, prior.object, prior.layer, prior.width_um)
                        != (head.kind, head.object, head.layer, head.width_um)
                    || !crate::transfer::covered_top_link(
                        entry,
                        link,
                        plan.deposits.get(row + 1)?.to,
                        head.width_um,
                    )
                {
                    return None;
                }
                links.push([link.to, link.from]);
                if links.len() + 1 == count {
                    break;
                }
                links.push([prior.to, entry]);
            }
        }
        Some(Self {
            moves,
            origin,
            forward,
            links,
        })
    }
    fn contains(&self, leg: usize, from: crate::Position, to: crate::Position) -> bool {
        if leg >= self.moves.len() {
            return self
                .links
                .get(leg - self.moves.len())
                .is_some_and(|&[start, end]| Self::follows(start, end, from, to));
        }
        let last = self.moves.last().unwrap();
        let j = if self.forward {
            leg
        } else {
            self.moves.len() - 1 - leg
        };
        let m = self.moves[j];
        let prior = if j == 0 {
            self.origin
        } else {
            self.moves[j - 1].to
        };
        let (start, end) = if self.forward {
            (if leg == 0 { last.to } else { prior }, m.to)
        } else {
            (m.to, prior)
        };
        (m.kind, m.layer, m.object) == (last.kind, last.layer, last.object)
            && Self::follows(start, end, from, to)
    }

    fn follows(
        start: crate::Position,
        end: crate::Position,
        from: crate::Position,
        to: crate::Position,
    ) -> bool {
        let original = xy_um(from, end);
        let len = xy_um(from, to);
        if start != from
            || len == 0.
            || original == 0.
            || len > original + 1.
            || from[2] != to[2]
            || from[2] != end[2]
        {
            return false;
        }
        (0..2).all(|a| {
            ((to[a] - from[a]) as f64 - (end[a] - from[a]) as f64 * len / original).abs() <= 1.
        })
    }
}

/// Rounding of the filament on each line, in nanometres.
const E_STEP_NM: i64 = 10;

impl Audit {
    /// Whatever the policy, the nozzle leaves without pressure and at the planned height,
    /// wipes over what it has just printed, and gets back all of its filament.
    fn check_native_gap(
        &self,
        observed: &ObservedGap<'_>,
        t: &crate::Transfer,
        choice: RetractionDecision,
        areas: &mut Areas,
        audit: &mut TransferAudit,
        errors: &mut Checks,
    ) -> Result<()> {
        const LOW: &str = "The nozzle does not rise above the print on its way to the next object";
        let &ObservedGap { printed, k, start, line, motion, arrival, .. } = observed;
        let Printed { plan, gaps, .. } = printed;
        let mut error = |line, message: &str| errors.note(line, Severity::Error, message);
        let gap = &gaps[k];
        let retract = choice == RetractionDecision::Retract;
        let budget = i64::from(self.retract.distance_um) * 1000;
        let near = |pulled: i64, wanted: i64| (pulled - wanted).abs() <= E_STEP_NM * 64;
        let next = To::Deposit;
        let (finished, begun) = plan.deposits.split_at(gap.before_deposit);
        let objects = finished.last().zip(begun.first()).map(|(last, next)| [last.object, next.object]);
        let another = self.one_by_one && objects.is_some_and(|[last, next]| last != next);
        if another != arrival.is_some() {
            error(line, LOW);
        }
        let (mut pulled, mut legs) = (0, 0);
        let mut from = gap.from;
        let mut way = Way::new(gap.from);
        // On the way there can be paths that round to a point, which it reaches and leaves as any
        // other. One without any length shows only by what comes next, since the nozzle does not
        // turn on a way without retraction. None is above both ends of the gap, as a lift is, but
        // for the last ones of a finished object.
        let mut dots = false;
        let heights = gap.from[2].min(gap.to[2])..=gap.from[2].max(gap.to[2]);
        for &(line, item) in motion {
            let (Some(e), Some(f)) = (item.delta_nm, item.feed_milli) else {
                error(line, "Incomplete transfer sample");
                continue;
            };
            let to = t.points.get(legs).copied();
            let goes_on = match item.kind {
                SampleKind::Still => e != 0,
                SampleKind::Filament => e < 0,
                _ => !way.direct || to.is_some_and(|to| to[..2] != from[..2]),
            };
            let finishes = arrival.is_some_and(|arrival| legs < arrival) && from[2] > gap.from[2];
            let is_height = heights.contains(&from[2]) || finishes;
            let ends = way.legs > 0 && near(pulled, 0) && goes_on && is_height;
            dots |= ends || matches!(item.kind, SampleKind::Still) && e > 0;
            if ends {
                // Only the listing says what the path is that rounds to a point.
                let end = (from, To::Dot(line));
                if let Some(message) = self.check_way(observed, &way, end, retract, dots, areas, audit)? {
                    error(line, message);
                }
                way = Way::new(from);
                way.after_dot = true;
            }
            pulled -= e;
            if matches!(item.kind, SampleKind::Still) {
                way.after_dot |= e > 0;
                continue;
            }
            if matches!(item.kind, SampleKind::Filament) {
                // Studio leaves out a feed in the same whole mm/min as the last.
                if f / 1000 != self.filament_mm_s(e) * 60 || !retract || e == 0 {
                    error(line, "Invalid stationary retraction feed or amount");
                }
                continue;
            }
            let Some(to) = to else {
                error(line, "Extra transfer leg");
                continue;
            };
            let expected = std::array::from_fn(|j| start[j] + (to[j] - gap.from[j]) * 1000);
            if item.xyz_nm != Some(expected) {
                error(line, "Transfer leaves planned route");
            }
            if legs < t.wipe_count {
                if !retract || e > 0 || to[2] != from[2] || !printed.on_last_stroke(k, to) {
                    error(line, "Invalid wipe trajectory");
                }
                way.from = to;
            } else {
                let direct = near(pulled, 0);
                let kept = way.legs == 0 || way.direct == direct;
                if way.legs == 0 {
                    way.line = line;
                }
                way.direct = direct;
                way.legs += 1;
                if to[..2] == way.from[..2] {
                    // Also at the end of a spiral.
                    way.across = None;
                } else if to[..2] != from[..2] {
                    way.across.get_or_insert(from[2]);
                }
                if e != 0 || !kept || !direct && !(retract && near(pulled, budget)) {
                    error(line, "Incomplete retraction or E during lifted travel");
                }
            }
            way.peak = way.peak.max(to[2]);
            legs += 1;
            from = to;
            if arrival == Some(legs) {
                let top = finished.iter().map(|deposit| deposit.to[2]).max();
                if !top.is_some_and(|top| self.rises_above(&way, top, retract)) {
                    error(line, LOW);
                }
                way.arrived = true;
            }
        }
        if from != gap.to || legs != t.moves.len() || !near(pulled, 0) {
            error(line, "Unbalanced transfer or missing endpoint");
        }
        if let Some(message) = self.check_way(observed, &way, (gap.to, next), retract, dots, areas, audit)? {
            error(line, message);
        }
        // The decision is made before the ends are rounded. Studio makes none on the way to another
        // object, where it always retracts: `rises_above` has checked that.
        let long = xy_um(gap.from, gap.to) > f64::from(self.retract.min_travel_um) - 2.;
        if retract && arrival.is_none() && !long && !dots && gap.from[2] == gap.to[2] {
            error(line, "Invalid retraction decision for original gap");
        }
        audit.wipes += usize::from(t.wipe_count > 0);
        audit.pairs += usize::from(retract);
        match t.kind {
            LiftKind::Direct => {}
            LiftKind::Normal => audit.normal += 1,
            LiftKind::Slope => audit.slopes += 1,
            LiftKind::Spiral => audit.spirals += 1,
        }
        Ok(())
    }
}

impl Audit {
    /// Whether the nozzle leaves without pressure and rises above all that is printed, by the
    /// configured lift, before it moves across. `Validate` finds out whether it hits a finished
    /// object where it sinks again.
    fn rises_above(&self, way: &Way, top: i64, retract: bool) -> bool {
        let empty = self.retract.distance_um == 0 || retract && !way.direct;
        empty && way.across.is_some_and(|z| z >= top + i64::from(self.hop.height_um))
    }

    /// Whether the nozzle leaves without pressure and at the planned height, or what is wrong.
    /// Even with a retraction in the gap it can keep its filament for a part of the way, from or
    /// to a path that rounds to a point, or after the scan of the first layer.
    #[allow(clippy::too_many_arguments)]
    fn check_way(
        &self,
        observed: &ObservedGap<'_>,
        way: &Way,
        (to, next): (Position, To),
        retract: bool,
        dots: bool,
        areas: &mut Areas,
        audit: &mut TransferAudit,
    ) -> Result<Option<&'static str>> {
        if way.arrived {
            return Ok(None);
        }
        let changed = way.from[2] != to[2];
        if (way.direct || !retract) && self.retract.distance_um > 0 {
            // The decision is made before the ends are rounded.
            let long = xy_um(way.from, to) > f64::from(self.retract.min_travel_um) + 2.;
            if changed && self.retract.on_layer_change || retract && !changed && !dots {
                return Ok(Some("Invalid retraction decision for original gap"));
            }
            if long {
                audit.direct += 1;
                let fault = self.check_direct(observed, way, (to, next), dots, areas)?;
                if fault.is_some() {
                    return Ok(fault);
                }
            }
        }
        // Studio may also lift where a wipe has already come back.
        let moves = changed || way.from[..2] != to[..2];
        let z = way.from[2];
        let lifts = |lift: bool| self.lifts(z).map(|by| (z + if lift { by } else { 0 }).max(to[2]));
        let lifted = lifts(retract && !way.direct && self.retract.distance_um > 0).contains(&way.peak);
        let wrong = !lifted && (moves || !lifts(false).contains(&way.peak));
        Ok(wrong.then_some("Transfer clearance differs from configured lift"))
    }

    /// `GCode::needs_retraction()`: why the nozzle may not go a long way under pressure. It may
    /// only go to a fill, not away from an outer wall, and inside the areas of the object.
    fn check_direct(
        &self,
        observed: &ObservedGap<'_>,
        way: &Way,
        (to, next): (Position, To),
        dots: bool,
        areas: &mut Areas,
    ) -> Result<Option<&'static str>> {
        let ObservedGap { body, printed: Printed { plan, gaps, starts }, k, .. } = *observed;
        let after = gaps[k].before_deposit;
        let (Some(&(start, role)), Some(deposit)) = (starts.get(after), plan.deposits.get(after)) else {
            return Ok(Some("No retraction on a long way to an unknown path"));
        };
        let named = |line, roles: &[Role]| {
            body.feature(line).map(|name| roles.iter().any(|role| role.name() == name))
        };
        // The names of paths in the listing also tell about those without length. Without any, the
        // nozzle can still go on from an overhang at the end of an inner wall.
        let left = after.checked_sub(1).filter(|_| !way.after_dot).map(|last| starts[last].1);
        let leaves = |roles: &[Role]| {
            named(way.line, roles).unwrap_or(left.is_some_and(|role| roles.contains(&role)))
        };
        let leads = |roles: &[Role]| match next {
            To::Deposit => roles.contains(&role),
            To::Dot(line) => named(line, roles) == Some(true),
        };
        if leads(&[Role::Perimeter, Role::ExternalPerimeter, Role::OverhangPerimeter]) {
            return Ok(Some("Invalid retraction decision for original gap"));
        }
        // Rows of a top surface that end close to each other are one path for Studio, whose links
        // are no travels.
        const ROW: [Role; 1] = [Role::TopSolidInfill];
        let rows = [after.checked_sub(1), Some(after)].into_iter().flatten().filter(|&i| starts[i].1 == ROW[0]);
        let reach = 3 * rows.map(|i| plan.deposits[i].width_um).max().unwrap_or(0) + 2;
        let one = dots || start == Start::Jump;
        let linked = one && way.from[2] == to[2] && xy_um(way.from, to) <= reach as f64;
        if linked && leaves(&ROW) && leads(&ROW) {
            return Ok(None);
        }
        let outer: &[Role] = match body.feature(way.line) {
            Some(_) => &[Role::ExternalPerimeter, Role::OverhangPerimeter],
            None => &[Role::ExternalPerimeter],
        };
        if leaves(outer) {
            return Ok(Some("No retraction on a long way from an outer wall"));
        }
        let Some(beside_um) = self.beside_um else { return Ok(Some(NOT_SET)) };
        let owner = match next {
            To::Deposit => Some((deposit.object, deposit.layer)),
            To::Dot(_) => None,
        };
        let units = |um: u32| f64::from(um) * UNITS_PER_UM;
        let limits = [units(beside_um), units(self.retract.min_travel_um)];
        areas.fault([way.from, to], owner, leads(&[Role::Brim]), limits)
    }

    /// How fast an amount of filament moves on its own. A negative one is pulled.
    fn filament_mm_s(&self, amount_nm: i64) -> i64 {
        let speed = if amount_nm < 0 { self.retract.speed_mm_s } else { self.retract.deretract_speed() };
        speed.into()
    }

    /// How far the nozzle may rise from a height, in micrometres. There are two answers at a
    /// limit, since Studio adds up the heights of the layers. Both limits may be the same.
    fn lifts(&self, z: i64) -> [i64; 3] {
        [z - 1, z, z + 1].map(|z| {
            if self.hop.lifts_at(z) { self.hop.height_um.into() } else { 0 }
        })
    }

    /// The nozzle wipes over what it has printed last, pulls its filament and then rises
    /// without leaving the bed. Before that it can go on to paths that round to a point.
    fn check_departure(
        &self,
        body: &Body,
        printed: Printed<'_>,
        start: Option<[i64; 3]>,
        errors: &mut Checks,
    ) {
        let mut lines = body.departure().peekable();
        let first = lines.peek().map_or(0, |line| line.0);
        let mut error = |line, message: &str| errors.note(line, Severity::Error, message);
        let (Some([low, high]), Some(last), Some(start)) =
            (self.departure, printed.plan.deposits.last(), start)
        else {
            if lines.next().is_some() || self.departure.is_some() {
                error(first, "Unexpected departure");
            }
            return;
        };
        let inside = |axis: usize, nm: i64| (low[axis] * 1000..=high[axis] * 1000).contains(&nm);
        let budget = i64::from(self.retract.distance_um) * 1000;
        let shortest = f64::from(self.retract.min_travel_um);
        let near = |pulled: i64, wanted: i64| (pulled - wanted).abs() <= E_STEP_NM * 64;
        let (mut pulled, mut at) = (0, start);
        // Where the last path was, whether the nozzle has left it, and not only upwards. Then it
        // has to arrive at another one.
        let (mut path, mut left, mut away) = (start, false, false);
        for (line, sample) in lines {
            let known = sample.as_ref().and_then(|s| Some((s, s.xyz_nm?, s.delta_nm?)));
            let Some((sample, to, e)) = known else {
                error(line, "Incomplete departure sample");
                continue;
            };
            pulled -= e;
            let empty = near(pulled, budget);
            let rises = e == 0 && empty && to[..2] == at[..2] && to[2] > at[2] && inside(2, to[2]);
            let expected = match sample.kind {
                SampleKind::Comment | SampleKind::Acceleration | SampleKind::Feed => true,
                SampleKind::Still => e <= 0 || near(e, 0) && near(pulled, 0),
                SampleKind::Filament => {
                    let feed = sample.feed_milli.map(|f| f / 1000);
                    let arrives = left && e > 0 && near(pulled, 0);
                    if arrives {
                        (path, left, away) = (at, false, false);
                    }
                    (e < 0 || arrives) && feed == Some(self.filament_mm_s(e) * 60)
                }
                SampleKind::Spatial if e == 0 => {
                    let above = to[2] >= path[2] && (0..3).all(|i| inside(i, to[i]));
                    let length = (0..2).map(|i| (to[i] - path[i]) as f64 / 1000.).fold(0., f64::hypot);
                    let decides = to[2] == path[2] || !self.retract.on_layer_change;
                    let direct = near(pulled, 0) && (budget == 0 || length <= shortest + 2. && decides);
                    if direct {
                        path = to;
                    } else {
                        (left, away) = (true, away || !rises);
                    }
                    rises || above && (empty || direct)
                }
                SampleKind::Spatial | SampleKind::Faint => {
                    let on = std::array::from_fn(|i| last.to[i] + (to[i] - start[i]) / 1000);
                    let wipes = e <= 0 && to[2] == at[2] && path == start && !away;
                    wipes && printed.on_last_stroke(printed.gaps.len(), on)
                }
                SampleKind::Arc { center_nm, .. } => {
                    let radius = (0..2).map(|i| (center_nm[i] - at[i]) as f64).fold(0., f64::hypot);
                    let radius = radius.ceil() as i64;
                    let fits = |i| inside(i, center_nm[i] - radius) && inside(i, center_nm[i] + radius);
                    left = true;
                    rises && (0..2).all(fits)
                }
            };
            if !expected {
                error(line, "Unexpected motion after the last path");
            }
            at = to;
        }
        let height = last.to[2] + (path[2] - start[2]) / 1000;
        let lifts = if budget > 0 { self.lifts(height) } else { [0; 3] };
        if away || !near(pulled, budget) || !lifts.contains(&((at[2] - path[2]) / 1000)) {
            error(first, "Incomplete retraction or lift after the last path");
        }
    }
}

const NOT_SET: &str = "No retraction on a long way, against the settings";

/// The way from the end of a path, or of the wipe after it, to the next path.
struct Way {
    from: Position,
    /// Of the first move.
    line: usize,
    peak: i64,
    /// How high it is when it first moves across.
    across: Option<i64>,
    /// It goes to another object, by the rules for that.
    arrived: bool,
    legs: usize,
    /// The filament stays in the nozzle.
    direct: bool,
    /// The path before it rounds to a point.
    after_dot: bool,
}
impl Way {
    fn new(from: Position) -> Self {
        Self { from, line: 0, peak: from[2], across: None, arrived: false, legs: 0, direct: false, after_dot: false }
    }
}

/// What a way leads to: the deposit after its gap, or a path that rounds to a point, with a line
/// after it.
#[derive(Clone, Copy)]
enum To {
    Deposit,
    Dot(usize),
}

/// Studio's units in a micrometre.
const UNITS_PER_UM: f64 = 100.;

/// The objects under the ways.
struct Areas<'a> {
    placements: &'a [Placement],
    grounds: &'a [Artifact<Grounds>],
    /// The shift of brims from the coordinates of the machine.
    brims: clipper6::Point,
    /// Ways come layer by layer and object by object.
    last: Option<((usize, LayerId), Ground)>,
}

impl Areas<'_> {
    /// What is wrong with a way to a path of an object. Nothing says to which one a path belongs
    /// that rounds to a point, so that any of them will do.
    fn fault(
        &mut self,
        way: [Position; 2],
        owner: Option<(mesh::ObjectId, LayerId)>,
        brim: bool,
        [beside, longest]: [f64; 2],
    ) -> Result<Option<&'static str>> {
        // Without sparse infill Studio always retracts.
        let mut fault = NOT_SET;
        for (slot, (placement, grounds)) in self.placements.iter().zip(self.grounds).enumerate() {
            let layer = match owner {
                Some((object, layer)) => (object == placement.id).then_some(layer),
                None => grounds.layer_at(way[1][2]),
            };
            let Some(layer) = layer.filter(|_| grounds.sparse) else { continue };
            // Studio looks for brims, which have the coordinates of the machine, as if they had
            // those of the object.
            let shift = if brim { self.brims } else { placement.shift()? };
            let way = way.map(|[x, y, _]| {
                let local = |um: i64, shift: i32| um as f64 * UNITS_PER_UM - f64::from(shift);
                [local(x, shift.x), local(y, shift.y)]
            });
            if self.last.as_ref().is_none_or(|(place, _)| *place != (slot, layer)) {
                let (slices, walls) = grounds.at(layer).ok_or("Missing layer of an object")?;
                self.last = Some(((slot, layer), Ground::new(slices, walls)));
            }
            let Some((_, ground)) = &self.last else { continue };
            match ground.fault(way, beside, longest) {
                None => return Ok(None),
                Some(Fault::Outside) => fault = "No retraction on a long way outside of the infill",
                Some(Fault::Through) => fault = "No retraction on a long way through a wall",
                Some(Fault::Beside) => fault = "No retraction on a long way beside a wall",
            }
        }
        Ok(Some(fault))
    }
}

impl Printed<'_> {
    /// Whether a point is on the material of the stroke before a gap, or on a link between its
    /// rows.
    fn on_last_stroke(self, k: usize, to: Position) -> bool {
        let Self { plan, gaps: all, .. } = self;
        let last = plan.deposits[self.after(k) - 1];
        let reach = (last.width_um / 2 + 2) as f64;
        // Studio wipes from the end of a loop to the second of its points, past the first, and on
        // along the loop. Both can be in one micrometre, where the plan only has the first.
        if let Some(run) = self.loop_before(k) {
            let before = run.start.checked_sub(1).map(|i| plan.deposits[i].to);
            let first = all.partition_point(|gap| gap.before_deposit < run.start);
            let mut gaps = all[first..k].iter().peekable();
            let gap = gaps.next_if(|gap| gap.before_deposit == run.start).map(|gap| gap.to);
            let mut from = gap.or(before).or(plan.start).unwrap_or(last.to);
            let second = plan.deposits[run.start].to;
            if [from, second].iter().any(|&point| distance_um(to, [last.to, point]) <= reach) {
                return true;
            }
            for (i, m) in run.clone().zip(&plan.deposits[run]) {
                from = gaps.next_if(|gap| gap.before_deposit == i).map_or(from, |gap| gap.to);
                if distance_um(to, [from, m.to]) <= reach {
                    return true;
                }
                from = m.to;
            }
        }
        let mut links = all[..k].iter().rev();
        let mut rows = (0..=k).rev().map(|k| {
            let start = k.checked_sub(1).map(|k| &all[k]);
            let first = start.map_or(0, |gap| gap.before_deposit);
            let from = start.map(|gap| gap.to).or(plan.start).unwrap_or(plan.deposits[first].to);
            (first..self.after(k), from, start.is_some_and(|gap| gap.top_link))
        });
        loop {
            let Some((row, mut from, linked)) = rows.next() else { return false };
            for m in &plan.deposits[row] {
                let on = (m.object, m.layer) == (last.object, last.layer)
                    && distance_um(to, [from, m.to]) <= reach;
                if on {
                    return true;
                }
                from = m.to;
            }
            let link = links.next().filter(|_| linked);
            let Some(link) = link else { return false };
            if distance_um(to, [link.from, link.to]) <= reach {
                return true;
            }
        }
    }
}

fn distance_um(p: crate::Position, [a, b]: [crate::Position; 2]) -> f64 {
    let sub = |a: crate::Position, b: crate::Position| [(a[0] - b[0]) as f64, (a[1] - b[1]) as f64];
    let (along, to) = (sub(b, a), sub(p, a));
    let square = along[0] * along[0] + along[1] * along[1];
    let share = if square > 0. {
        ((to[0] * along[0] + to[1] * along[1]) / square).clamp(0., 1.)
    } else {
        0.
    };
    (to[0] - along[0] * share).hypot(to[1] - along[1] * share)
}

struct ObservedGap<'a> {
    body: &'a Body,
    printed: Printed<'a>,
    choices: &'a [RetractionDecision],
    k: usize,
    start: [i64; 3],
    line: usize,
    motion: &'a [(usize, Sample)],
    /// After how many legs the nozzle is above another object.
    arrival: Option<usize>,
}
impl Audit {
    fn check_gap(
        &self,
        observed: ObservedGap<'_>,
        t: &crate::Transfer,
        choice: RetractionDecision,
        audit: &mut TransferAudit,
        errors: &mut Checks,
    ) {
        let ObservedGap {
            printed: Printed { plan, gaps, .. },
            choices,
            k,
            start,
            line,
            motion,
            ..
        } = observed;
        let gap = &gaps[k];
        let d = xy_um(gap.from, gap.to);
        let changed = gap.from[2] != gap.to[2];
        let required = (changed && self.retract.on_layer_change)
            || (d > 0. && d >= f64::from(self.retract.min_travel_um));
        let retract = choice == RetractionDecision::Retract;
        let fill_pair = || {
            let i = gap.before_deposit;
            let a = plan.deposits.get(i.checked_sub(1)?)?;
            let b = plan.deposits.get(i)?;
            (a.kind.is_fill() && b.kind.is_fill() && (a.object, a.layer) == (b.object, b.layer))
                .then_some((a.object, a.layer))
        };
        let linked = plan.connects_top_rows(gap);
        if t.gap != *gap
            || gap.top_link != linked
            || (linked && gap.fill_pair != fill_pair())
            || linked != t.is_top_link()
            || (choice == RetractionDecision::TopLink) != (required && linked)
            || (choice != RetractionDecision::Direct) != required
            || (choice == RetractionDecision::Infill
                && (changed || gap.fill_pair.is_none() || gap.fill_pair != fill_pair()))
        {
            errors.note(
                line,
                Severity::Error,
                "Invalid retraction decision for original gap",
            );
        }
        let budget = if retract {
            i64::from(self.retract.distance_um) * 1000
        } else {
            0
        };
        let mut remaining = budget;
        let mut primed = false;
        let mut legs = 0;
        let mut peak = gap.from[2];
        let mut from = gap.from;
        let mut departure = from;
        let mut wiped = 0.;
        let stroke = (t.wipe_count > 0)
            .then(|| Stroke::before(plan, k, choices, t.wipe_count))
            .flatten();
        let mut pre = 0;
        for &(line, item) in motion {
            let (Some(e), Some(f)) = (item.delta_nm, item.feed_milli) else {
                errors.note(line, Severity::Error, "Incomplete transfer sample");
                continue;
            };
            let rate = f as f64 / 60000.;
            if primed || f <= 0 {
                errors.note(
                    line,
                    Severity::Error,
                    "Motion after prime or invalid transfer feed",
                );
            }
            if matches!(item.kind, SampleKind::Filament) {
                if f != self.filament_mm_s(e) * 60000 || !retract || e == 0 {
                    errors.note(
                        line,
                        Severity::Error,
                        "Invalid stationary retraction feed or amount",
                    );
                }
                if e > 0 {
                    if remaining != 0 || e != budget || legs != t.moves.len() {
                        errors.note(line, Severity::Error, "Wrong prime amount or position");
                    }
                    primed = true;
                } else {
                    if legs == 0 && t.wipe_count > 0 {
                        pre -= e;
                    } else if legs != t.wipe_count {
                        errors.note(line, Severity::Error, "Retraction outside the wipe boundary");
                    }
                    remaining += e;
                }
                continue;
            }
            let Some(to) = t.points.get(legs).copied() else {
                errors.note(line, Severity::Error, "Extra transfer leg");
                continue;
            };
            let expected = std::array::from_fn(|j| start[j] + (to[j] - gap.from[j]) * 1000);
            if item.xyz_nm != Some(expected) {
                errors.note(line, Severity::Error, "Transfer leaves planned route");
            }
            if legs < t.wipe_count {
                let len = xy_um(from, to);
                wiped += len;
                remaining += e;
                let valid = self.wipe.is_some_and(|w| {
                    let fraction = (wiped / f64::from(w.distance_um)).min(1.);
                    let available = budget - pre;
                    let expected = (available as f64 * 0.95 * fraction).min((available - 1000) as f64);
                    wiped <= f64::from(w.distance_um) + 1.
                        && ((available - remaining) as f64 - expected).abs() <= 500.0001
                });
                if !valid
                    || !stroke.as_ref().is_some_and(|s| s.contains(legs, from, to))
                    || e > 0
                    || !retract
                    || rate * e.unsigned_abs() as f64
                        > f64::from(self.retract.speed_mm_s) * len * 1000. + 1e-5
                {
                    errors.note(
                        line,
                        Severity::Error,
                        "Invalid wipe trajectory, distance or E velocity",
                    );
                }
                departure = to;
            } else if e != 0 || remaining != 0 {
                errors.note(
                    line,
                    Severity::Error,
                    "Incomplete retraction or E during lifted travel",
                );
            }
            peak = peak.max(to[2]);
            legs += 1;
            from = to;
        }
        if from != gap.to || legs != t.moves.len() || retract != primed || remaining != 0 {
            errors.note(line, Severity::Error, "Unbalanced transfer or missing endpoint");
        }
        if t.wipe_count > 0 {
            audit.wipes += 1;
            audit.loop_wipes += usize::from(stroke.is_some_and(|s| s.forward));
            if self
                .wipe
                .is_none_or(|w| pre != budget / 1000 * i64::from(w.before_percent) / 100 * 1000)
            {
                errors.note(line, Severity::Error, "Wrong pre-wipe amount");
            }
        }
        let z = departure[2];
        let lift = retract
            && departure[..2] != gap.to[..2]
            && self.hop.lifts_at(z);
        let expected = (z + if lift { i64::from(self.hop.height_um) } else { 0 }).max(gap.to[2]);
        if peak != expected || (t.kind == LiftKind::Direct) != (peak == z.max(gap.to[2])) {
            errors.note(
                line,
                Severity::Error,
                "Transfer clearance differs from configured lift",
            );
        }
        if t.kind != LiftKind::Direct {
            // A vertical lift is the safe fallback if a spiral leaves the bed.
            let permitted = match self.hop.strategy {
                HopStrategy::Normal => t.kind == LiftKind::Normal,
                HopStrategy::Slope => t.kind == LiftKind::Slope,
                HopStrategy::Spiral => matches!(t.kind, LiftKind::Spiral | LiftKind::Normal),
                HopStrategy::Auto => !changed || t.kind != LiftKind::Slope,
            };
            if !permitted {
                errors.note(line, Severity::Error, "Lift differs from configured strategy");
            }
        }
        audit.pairs += usize::from(retract);
        match t.kind {
            LiftKind::Direct => {}
            LiftKind::Normal => audit.normal += 1,
            LiftKind::Slope => audit.slopes += 1,
            LiftKind::Spiral => audit.spirals += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fill, Move, MoveKind};

    #[test]
    fn transfers_fill_the_gaps_of_the_plan_and_may_return_to_the_same_micrometre() {
        let deposit = |x| Move {
            to: [x, 0, 200],
            kind: MoveKind::Line(Fill::Solid),
            width_um: 420,
            height_um: 200,
            object: mesh::ObjectId(1),
            layer: pipeline::LayerId(0),
        };
        let deposits = [1000, 2000, 3000, 5000].map(deposit).to_vec();
        let gap = |before: usize, to: i64| {
            Gap::new(before, [&deposits[before - 1], &deposits[before]], [to, 0, 200])
        };
        let planned = gap(3, 4000);
        let plan = DepositPlan {
            gaps: Artifact::new(vec![planned]),
            deposits: deposits.clone(),
            ..Default::default()
        };
        let starts = [Start::Stroke, Start::On, Start::Jump, Start::Stroke].map(|start| (start, Role::Perimeter));
        let fills = |gaps: &[Gap]| Printed { plan: &plan, gaps, starts: &starts }.fills_gaps();
        assert!(fills(&[planned]) && fills(&[gap(2, 2000), planned]));
        // None can be missing, twice, elsewhere, or in place of the planned one.
        assert!(!fills(&[]) && !fills(&[gap(2, 2000)]) && !fills(&[planned, planned]));
        assert!(!fills(&[planned, gap(2, 2000)]) && !fills(&[gap(2, 2001), planned]));
        assert!(!fills(&[gap(3, 3000)]) && !fills(&[gap(3, 3000), planned]));
        // Nor is there one within a path, or at all if the plan is not Studio's.
        assert!(!fills(&[gap(1, 1000), planned]));
        assert!(!Printed { plan: &plan, gaps: &[gap(2, 2000), planned], starts: &[] }.fills_gaps());
    }

    /// Studio wipes on along a loop from its first point, also when it jumps on its way there.
    #[test]
    fn a_wipe_may_follow_the_start_of_a_loop_with_a_jump() {
        let to = |[x, y]: [i64; 2]| [x, y, 200];
        let deposit = |at| Move {
            to: to(at),
            kind: MoveKind::Wall { depth: 0 },
            width_um: 420,
            height_um: 200,
            object: mesh::ObjectId(1),
            layer: pipeline::LayerId(0),
        };
        // Another loop, and one with a jump along its far side.
        let first = [[-9000, 0], [-9000, 9000], [-5000, 0]];
        let around = [[1000, 0], [1000, 1000], [9000, 1000], [9000, 9000], [0, 9000]];
        let plan = |end: &[[i64; 2]], wall_loops| DepositPlan {
            start: Some(to([-5000, 0])),
            wall_loops,
            deposits: [&first[..], &around, end].concat().into_iter().map(deposit).collect(),
            ..Default::default()
        };
        let wall = deposit([0, 0]);
        let gap = |before: usize, at| Gap::new(before, [&wall, &wall], to(at));
        let starts = |jumps: std::ops::Range<usize>| -> Vec<_> {
            let start = |i| match i {
                0 | 3 => Start::Stroke,
                _ if jumps.contains(&i) => Start::Jump,
                _ => Start::On,
            };
            (0..12).map(|i| (start(i), Role::Perimeter)).collect()
        };

        let once = plan(&[[0, 60]], vec![0..3, 3..7, 7..9]);
        let gaps = [gap(3, [0, 0]), gap(7, [5000, 9000])];
        let jumps = starts(7..8);
        let printed = Printed { plan: &once, gaps: &gaps, starts: &jumps[..9] };
        let on = |at| printed.on_last_stroke(gaps.len(), to(at));
        // Back along the last run, over the seam, and along the first run.
        assert!(on([0, 500]) && on([0, 0]) && on([1000, 0]) && on([1000, 1000]) && on([2000, 1000]));
        // Neither over the jump nor back to the loop before.
        assert!(!on([7000, 9000]) && !on([3000, 5000]) && !on([500, 500]));
        assert!(!on([-5000, 0]) && !on([-9000, 9000]));
        // At the jump the loop is not over, and there is only the way back.
        let on = |at| printed.on_last_stroke(1, to(at));
        assert!(on([9000, 5000]) && on([1000, 500]));
        assert!(!on([5000, 4500]) && !on([-9000, 5000]) && !on([-5000, 0]));
        // A loop that is over there has a long gap at its seam, which the wipe crosses to the
        // second point, or to the first if the second is too close for the plan.
        let over = [&jumps[..7], &[(Start::Stroke, Role::Perimeter), (Start::On, Role::Perimeter)]].concat();
        let on = |at| Printed { starts: &over, ..printed }.on_last_stroke(1, to(at));
        assert!(on([5000, 4500]) && on([4500, 4500]) && !on([4000, 4500]) && !on([-9000, 5000]));

        // It can jump just before its end, and also come back to where it was. Then the plan has
        // one loop, as it has no gap there.
        let end = [[0, 400], [0, 300], [0, 60]];
        let real = (vec![0..3, 3..9, 9..10, 10..11], [[200, 400], [200, 300]]);
        let none = (vec![0..3, 3..11], [[0, 400], [0, 300]]);
        for (loops, [a, b]) in [real, none] {
            let gaps = [gap(3, [0, 0]), gap(9, a), gap(10, b)];
            let (twice, jumps) = (plan(&end, loops), starts(9..11));
            let printed = Printed { plan: &twice, gaps: &gaps, starts: &jumps[..11] };
            let on = |at| printed.on_last_stroke(gaps.len(), to(at));
            assert!(on([0, 500]) && on([1000, 0]) && on([1000, 1000]) && on([2000, 1000]));
            assert!(!on([500, 700]) && !on([5000, 4500]) && !on([-5000, 0]) && !on([-9000, 9000]));
        }
    }
}
