//! Scalar acceleration requests for the firmware and Cartesian planner.
//! An axis may still limit a directed move below its requested acceleration.
use crate::{AxisLimits, Branch, Fill, MotionLimits, MoveKind, Planning, PrintPlan, Regions, geometry};
use crate::{InfillPaths, Segment};
use pipeline::{Artifact, Port, Result, Stage};
use pipeline::{Boundary, LayerPort, Window};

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

impl AccelerationSettings {
    /// Those that count in Studio's order, for the key of a stage: without a default to go back
    /// to, paths do not have their own.
    pub(crate) fn effective(self) -> Self {
        let Self { travel, first_travel, short_travel, .. } = self;
        match self.default {
            0 => Self { travel, first_travel, short_travel, ..Self::default() },
            _ => self,
        }
    }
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
    /// None if the moves have their accelerations from Studio's algorithms.
    pub exposed: Option<Port<Vec<usize>>>,
    pub plan: Port<AccelerationPlan>,
}

fn needs_exposure(p: &Planning) -> bool {
    p.acceleration.default != 0 && (p.acceleration.top != 0 || p.profile.controller.is_some())
}

pub(crate) fn classify(
    p: &Planning,
    top: &LayerPort<InfillPaths>,
    regions: &LayerPort<Regions>,
) -> Option<LayerPort<Vec<Segment>>> {
    needs_exposure(p).then(|| {
        if p.surfaces.is_some() {
            return top.derive("Exposed tops", |paths| {
                let mut out: Vec<_> = paths.segments.iter().copied().map(canonical).collect();
                out.sort_unstable();
                out
            });
        }
        let above = regions.window(1..=1, Boundary::Empty).expect("next layer");
        top.zip(&above).map(Exposed)
    })
}

// Path ordering can reverse a stroke. Exposure belongs to the undirected line.
fn canonical([a, b]: Segment) -> Segment {
    if a <= b { [a, b] } else { [b, a] }
}

#[derive(Hash)]
struct Exposed;
impl Stage for Exposed {
    type Input = (Artifact<InfillPaths>, Artifact<Window<Regions>>);
    type Output = Vec<Segment>;
    const NAME: &'static str = "Exposed tops";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Local top strokes · coverage by the next layer".into()
    }
    fn run(&self, (top, window): &Self::Input) -> Result<Self::Output> {
        let above = window.at(1).filter(|r| !r.is_empty());
        let mut out = Vec::new();
        for &line in &top.segments {
            if let Some(regions) = above
                && geometry::covers(regions, line)?
            {
                continue;
            }
            out.push(canonical(line));
        }
        out.sort_unstable();
        Ok(out)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<Segment>()
    }
}

#[derive(Hash)]
struct Locate;
impl Stage for Locate {
    type Input = (Artifact<PrintPlan>, Artifact<crate::PlacedLayers<Vec<Segment>>>);
    type Output = Vec<usize>;
    const NAME: &'static str = "Top moves";
    fn settings(&self) -> String {
        "Exposed top strokes in print order".into()
    }
    fn run(&self, (print, local): &Self::Input) -> Result<Self::Output> {
        let objects = crate::placed_layers(local)?;
        let mut exposed = Vec::new();
        for (i, (from, m)) in print.segments().enumerate() {
            if m.kind != MoveKind::Line(Fill::Top) {
                continue;
            }
            let &([x, y], stack) = objects.get(&m.object).ok_or("Missing surface geometry")?;
            let lines = stack.at(m.layer).ok_or("Missing surface layer")?;
            let line = canonical([from, m.to].map(|[a, b, _]| [a - x, b - y]));
            if lines.binary_search(&line).is_ok() {
                exposed.push(i);
            }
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
    type Input = (
        Artifact<(Artifact<PrintPlan>, Artifact<crate::TransferPlan>)>,
        Artifact<Vec<usize>>,
    );
    type Output = AccelerationPlan;
    const NAME: &'static str = "Acceleration";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let r = self.rates;
        format!(
            "Default {} · outer {} · top {} · travel {} mm/s²",
            r.default, r.outer, r.top, r.travel
        )
    }
    fn run(&self, (motion, exposed): &Self::Input) -> Result<Self::Output> {
        let (print, transfers) = &**motion;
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
        let mut routes = transfers.iter().peekable();
        let mut previous_surface = None;
        while mm_s2.len() < print.moves.len() {
            // Give every leg of the planned route the same request. Read
            // the destination role from the deposit just beyond that range.
            let route = routes.next_if(|t| t.moves.start == mm_s2.len());
            let i = route.map_or(mm_s2.len(), |t| t.moves.end);
            let m = print
                .moves
                .get(i)
                .filter(|m| m.kind != MoveKind::Travel)
                .ok_or("Missing acceleration destination")?;
            let top = surface.next_if_eq(&i).is_some();
            if let Some(t) = route {
                let crate::Gap { from, to, .. } = t.gap;
                let short = crate::machine::xy_um(from, to) < f64::from(self.threshold_um);
                // Keep the surface rate across a short, unretracted XY
                // connector between two exposed strokes of this object.
                let on_surface = top
                    && (short || t.is_top_link())
                    && t.moves.len() == 1
                    && from[2] == to[2]
                    && previous_surface == Some(m.object);
                let travel = if m.layer.0 == 0 {
                    first_travel
                } else if r.short_travel > 0 && m.kind.wall_depth() == Some(0) && short {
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
                MoveKind::Wall { depth: 0 }
                | MoveKind::OverhangWall { depth: 0, .. }
                | MoveKind::Line(Fill::ThinWall) => r.outer,
                MoveKind::Wall { .. } | MoveKind::OverhangWall { .. } => r.inner,
                MoveKind::Line(Fill::Top) if top => r.top,
                MoveKind::Line(Fill::Sparse) => r.sparse,
                _ => r.default,
            };
            previous_surface = top.then_some(m.object);
            mm_s2.push(rate(a));
        }
        if routes.next().is_some() || surface.next().is_some() {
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
        placements: &Port<Vec<crate::Placement>>,
        print: &Port<PrintPlan>,
        transfers: &Port<crate::TransferPlan>,
        native: Option<&Port<crate::native::Moves>>,
    ) -> Option<Self> {
        let rates = settings.acceleration;
        if rates.default == 0 {
            return None;
        }
        if let Some(moves) = native {
            let plan = moves.select("Acceleration", |m| &m.acceleration);
            return Some(Self { exposed: None, plan });
        }
        let exposed = if !needs_exposure(&settings) {
            Port::source("Default top acceleration", Artifact::new(vec![]))
        } else {
            let local = Port::gather(
                branches
                    .iter()
                    .map(|b| b.exposed_tops.as_ref().unwrap().all())
                    .collect(),
            );
            print.zip(&placements.zip(&local)).then(Locate)
        };
        let plan = print.zip(transfers).zip(&exposed).then(Select {
            rates,
            ceiling: settings.profile.controller.map_or(u32::MAX, |m| m.print_mm_s2),
            threshold_um: if rates.short_travel == 0 && rates.top == 0 {
                0
            } else {
                settings.machine.retraction.min_travel_um
            },
        });
        Some(Self { exposed: Some(exposed), plan })
    }
}
