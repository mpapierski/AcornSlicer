//! Scalar acceleration requests for the firmware and Cartesian planner.
//! An axis may still limit a directed move below its requested acceleration.
use crate::{AxisLimits, Branch, Fill, MotionLimits, MoveKind, Planning, PrintPlan, Regions, geometry};
use mesh::ObjectId;
use pipeline::{Artifact, LayerStack, Port, Result, Stage};

/// All rates are mm/s². Zero disables the default, inherits it for feature
/// overrides, or disables the short approach rule.
#[derive(Clone, Copy, Default, Debug, Hash, PartialEq, Eq)]
pub struct AccelerationSettings {
    pub default: u32,
    pub first: u32,
    pub outer: u32,
    pub inner: u32,
    pub top: u32,
    pub sparse: u32,
    pub travel: u32,
    pub first_travel: u32,
    pub short_travel: u32,
}

/// The X1C legacy Marlin profile uses the printing maximum for both P
/// and T. Keep the preset's physical XYZ ceilings separate from overrides.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ControllerLimits {
    pub axes: AxisLimits,
    pub e_velocity_mm_s: u32,
    pub e_acceleration_mm_s2: u32,
    pub print_mm_s2: u32,
    pub retract_mm_s2: u32,
    pub jerk_hundredths: [u32; 4],
}

#[derive(Default, Hash)]
pub struct AccelerationPlan {
    pub approach_mm_s2: u32,
    /// Exactly one entry per XYZ move, including lifts. Retract and
    /// unretract are E-only moves governed by the controller's R limit.
    pub mm_s2: Vec<u32>,
}

pub struct AccelerationBranch {
    pub exposed: Port<Vec<usize>>,
    pub plan: Port<AccelerationPlan>,
}

#[derive(Hash)]
struct Exposed {
    placements: Vec<(ObjectId, [i64; 2])>,
}

impl Stage for Exposed {
    type Input = (Artifact<PrintPlan>, Artifact<Vec<Artifact<LayerStack<Regions>>>>);
    type Output = Vec<usize>;
    const NAME: &'static str = "Exposed tops";
    fn settings(&self) -> String {
        "Top fill exposed to air anywhere along the next layer".into()
    }
    fn run(&self, (print, regions): &Self::Input) -> Result<Self::Output> {
        let objects = self
            .placements
            .iter()
            .zip(regions.iter())
            .map(|(&(id, xy), stack)| (id, (xy, stack)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut exposed = Vec::new();
        for (i, (from, m)) in print.segments().enumerate() {
            if m.kind != MoveKind::Line(Fill::Top) {
                continue;
            }
            let &([x, y], stack) = objects.get(&m.object).ok_or("Missing surface geometry")?;
            let local = [[from[0] - x, from[1] - y], [m.to[0] - x, m.to[1] - y]];
            if let Some(above) = stack.get(m.layer.0 + 1)
                && !above.is_empty()
                && geometry::covers(above, local)?
            {
                continue;
            }
            exposed.push(i);
        }
        Ok(exposed)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<usize>()
    }
}

#[derive(Hash)]
struct Select {
    rates: AccelerationSettings,
    ceiling: u32,
    threshold_um: u32,
}

impl Stage for Select {
    type Input = (Artifact<PrintPlan>, Artifact<Vec<usize>>);
    type Output = AccelerationPlan;
    const NAME: &'static str = "Acceleration";
    fn settings(&self) -> String {
        let r = self.rates;
        format!(
            "Default {} · outer {} · top {} · travel {} mm/s²",
            r.default, r.outer, r.top, r.travel
        )
    }
    fn run(&self, (print, exposed): &Self::Input) -> Result<Self::Output> {
        let r = self.rates;
        if r.default == 0 || self.ceiling == 0 {
            return Err("Acceleration limits must be positive".into());
        }
        let rate = |a: u32| if a == 0 { r.default } else { a }.min(self.ceiling);
        let first_travel = rate(if r.first_travel > 0 {
            r.first_travel
        } else {
            r.travel
        });
        let mut mm_s2 = Vec::with_capacity(print.moves.len());
        let mut surface = exposed.iter().copied().peekable();
        for (i, (from, m)) in print.segments().enumerate() {
            if m.kind == MoveKind::Travel {
                continue;
            }
            let top = surface.next_if_eq(&i).is_some();
            // A transfer can be Z up, XY, Z down. Select one setting for
            // the entire transfer based on its destination and XY distance.
            if i > mm_s2.len() {
                let start = print.start_of(mm_s2.len()).unwrap();
                let dx = (from[0] - start[0]) as f64;
                let dy = (from[1] - start[1]) as f64;
                let short = dx.hypot(dy) < f64::from(self.threshold_um);
                // Keep the surface rate across a short, unretracted XY
                // connector between two exposed strokes of this object.
                let on_surface = top
                    && short
                    && i == mm_s2.len() + 1
                    && start[2] == from[2]
                    && mm_s2.len().checked_sub(1).is_some_and(|prev| {
                        print.moves[prev].object == m.object && exposed.binary_search(&prev).is_ok()
                    });
                let travel = if m.layer.0 == 0 {
                    first_travel
                } else if r.short_travel > 0 && m.kind == (MoveKind::Wall { depth: 0 }) && short {
                    rate(r.short_travel)
                } else if on_surface {
                    rate(r.top).min(rate(r.travel))
                } else {
                    rate(r.travel)
                };
                mm_s2.resize(i, travel);
            }
            let a = match m.kind {
                _ if m.layer.0 == 0 && r.first > 0 => r.first,
                MoveKind::Wall { depth: 0 } => r.outer,
                MoveKind::Wall { .. } => r.inner,
                MoveKind::Line(Fill::Top) if top => r.top,
                MoveKind::Line(Fill::Sparse) => r.sparse,
                _ => r.default,
            };
            mm_s2.push(rate(a));
        }
        if mm_s2.len() != print.moves.len() || surface.next().is_some() {
            return Err("Acceleration roles disagree with motion".into());
        }
        Ok(AccelerationPlan {
            approach_mm_s2: first_travel,
            mm_s2,
        })
    }
    fn bytes(p: &AccelerationPlan) -> usize {
        p.mm_s2.capacity() * size_of::<u32>()
    }
}

#[derive(Hash)]
pub(crate) struct Directed(pub AxisLimits);
impl Stage for Directed {
    type Input = (Artifact<PrintPlan>, Artifact<AccelerationPlan>);
    type Output = MotionLimits;
    const NAME: &'static str = "Motion limits";
    fn settings(&self) -> String {
        format!("{} · per-move acceleration", self.0.settings())
    }
    fn run(&self, (p, rates): &Self::Input) -> Result<MotionLimits> {
        let mut limits = self.0.run(p)?;
        if limits.len() != rates.mm_s2.len() {
            return Err("Missing acceleration requests".into());
        }
        for (l, &rate) in limits.iter_mut().zip(&rates.mm_s2) {
            l.acceleration_mm_s2 = l.acceleration_mm_s2.min(f64::from(rate));
        }
        Ok(limits)
    }
    fn bytes(p: &MotionLimits) -> usize {
        AxisLimits::bytes(p)
    }
}

impl AccelerationBranch {
    pub(crate) fn build(
        settings: Planning,
        branches: &[Branch],
        plate: &mesh::Plate,
        print: &Port<PrintPlan>,
    ) -> Option<Self> {
        let rates = settings.acceleration;
        if rates.default == 0 {
            return None;
        }
        let exposed = if rates.top == 0 && settings.profile.controller.is_none() {
            Port::source("Default top acceleration", Artifact::new(vec![]))
        } else {
            let regions = Port::gather(branches.iter().map(|b| b.regions.all()).collect());
            let placements = crate::placements_um(branches, plate);
            print.zip(&regions).then(Exposed { placements })
        };
        let plan = print.zip(&exposed).then(Select {
            rates,
            ceiling: settings.profile.controller.map_or(u32::MAX, |m| m.print_mm_s2),
            threshold_um: if rates.short_travel == 0 && rates.top == 0 {
                0
            } else {
                settings.machine.retraction.min_travel_um
            },
        });
        Some(Self { exposed, plan })
    }
}
