//! Group parsed G1 instructions by positive spatial extrusion. This avoids
//! relying on command indices, the filament side table or preview line maps.
use super::{Checks, Issue, Sample, SampleKind, Severity, flow::Body};
use crate::{
    DepositPlan, HopSettings, LiftKind, Planning, RetractionDecision, RetractionSettings, TransferPlan,
    WipeSettings, machine::xy_um,
};
use pipeline::{Artifact, Result, Stage};

#[derive(Default, Hash)]
pub struct TransferAudit {
    pub gaps: usize,
    pub pairs: usize,
    pub wipes: usize,
    pub normal: usize,
    pub slopes: usize,
    pub spirals: usize,
    pub issues: Vec<Issue>,
}

#[derive(Hash)]
pub(super) struct Audit {
    retract: RetractionSettings,
    hop: HopSettings,
    wipe: Option<WipeSettings>,
}
impl From<&Planning> for Audit {
    fn from(p: &Planning) -> Self {
        Self {
            retract: p.machine.retraction,
            hop: p.hop.effective(),
            wipe: p.coordinated_wipe().then_some(p.wipe),
        }
    }
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);
impl Stage for Audit {
    type Input = Pair<Pair<Body, DepositPlan>, Pair<Vec<RetractionDecision>, TransferPlan>>;
    type Output = TransferAudit;
    const NAME: &'static str = "Check travel";
    fn settings(&self) -> String {
        "Replayed gaps · reverse strokes · lift clearance · signed E balance".into()
    }
    fn bytes(out: &TransferAudit) -> usize {
        size_of::<TransferAudit>() + out.issues.capacity() * size_of::<Issue>()
    }
    fn run(&self, (data, routes): &Self::Input) -> Result<TransferAudit> {
        let (body, plan) = &**data;
        let (choices, routes) = &**routes;
        let mut audit = TransferAudit::default();
        if body.blocked {
            return Ok(audit);
        }
        let mut errors = Checks::default();
        let mut count = 0;
        let mut pending = vec![];
        let mut last = None;
        let mut line = 0;
        for (base, block) in &body.blocks {
            for (i, s) in block.samples.iter().enumerate() {
                let Some(s) = s else {
                    continue;
                };
                if !matches!(s.kind, SampleKind::Spatial | SampleKind::Filament) {
                    continue;
                }
                line = base + i;
                if !matches!(s.kind, SampleKind::Spatial) || s.delta_nm.unwrap_or(0) <= 0 {
                    pending.push((line, s));
                    continue;
                }
                let index = count;
                count += 1;
                let start = last.replace(s.xyz_nm).flatten();
                if plan
                    .gaps
                    .get(audit.gaps)
                    .is_none_or(|g| g.before_deposit != index)
                {
                    if !pending.is_empty() {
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
                    plan,
                    k,
                    start,
                    line,
                    motion: &pending,
                };
                self.check_gap(observed, t, choice, &mut audit, &mut errors);
                pending.clear();
            }
        }
        if !pending.is_empty()
            || audit.gaps != plan.gaps.len()
            || audit.gaps != routes.len()
            || count != plan.deposits.len()
        {
            errors.note(line, Severity::Error, "Incomplete travel audit");
        }
        audit.issues = errors.issues;
        Ok(audit)
    }
}

/// Reconstruct the reversed segment from the original deposits, so a
/// wrong suffix in the planner cannot validate itself during replay.
fn on_stroke(plan: &DepositPlan, k: usize, leg: usize, from: crate::Position, to: crate::Position) -> bool {
    let index = plan.gaps[k].before_deposit;
    let first = if k == 0 {
        0
    } else {
        plan.gaps[k - 1].before_deposit
    };
    let Some(j) = index.checked_sub(leg + 1).filter(|&j| j >= first) else {
        return false;
    };
    let m = plan.deposits[j];
    let last = plan.deposits[index - 1];
    let end = if j != first {
        plan.deposits[j - 1].to
    } else if k > 0 {
        plan.gaps[k - 1].to
    } else {
        plan.start.unwrap_or(from)
    };
    let original = xy_um(from, end);
    let len = xy_um(from, to);
    if m.to != from
        || (m.kind, m.layer, m.object) != (last.kind, last.layer, last.object)
        || len == 0.
        || original == 0.
        || len > original + 1.
        || from[2] != to[2]
        || from[2] != end[2]
    {
        return false;
    }
    (0..2).all(|a| ((to[a] - from[a]) as f64 - (end[a] - from[a]) as f64 * len / original).abs() <= 1.)
}

struct ObservedGap<'a> {
    plan: &'a DepositPlan,
    k: usize,
    start: [i64; 3],
    line: usize,
    motion: &'a [(usize, &'a Sample)],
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
            plan,
            k,
            start,
            line,
            motion,
        } = observed;
        let gap = &plan.gaps[k];
        let d = xy_um(gap.from, gap.to);
        let changed = gap.from[2] != gap.to[2];
        let required = (changed && self.retract.on_layer_change)
            || (d > 0. && d >= f64::from(self.retract.min_travel_um));
        let retract = choice == RetractionDecision::Retract;
        let fill_pair = || {
            let i = gap.before_deposit;
            let a = plan.deposits.get(i.checked_sub(1)?)?;
            let b = plan.deposits.get(i)?;
            (matches!(a.kind, crate::MoveKind::Line(_))
                && matches!(b.kind, crate::MoveKind::Line(_))
                && (a.object, a.layer) == (b.object, b.layer))
                .then_some((a.object, a.layer))
        };
        if t.gap != *gap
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
                if f != i64::from(self.retract.speed_mm_s) * 60000 || !retract || e == 0 {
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
                    || !on_stroke(plan, k, legs, from, to)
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
            && z >= i64::from(self.hop.above_um)
            && (self.hop.below_um == 0 || z <= i64::from(self.hop.below_um));
        let expected = (z + if lift { i64::from(self.hop.height_um) } else { 0 }).max(gap.to[2]);
        if peak != expected || (t.kind == LiftKind::Direct) != (peak == z.max(gap.to[2])) {
            errors.note(
                line,
                Severity::Error,
                "Transfer clearance differs from configured lift",
            );
        }
        if t.kind != LiftKind::Direct {
            use crate::HopStrategy;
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
