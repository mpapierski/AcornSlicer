//! Geometric endpoint contact, independent of bridge masks and the
//! direction chooser. Each bead is a swept disk of its commanded width.
use crate::{Fill, MoveKind, Position, PrintPlan};
use mesh::ObjectId;
use pipeline::{Result, Stage};
use std::collections::HashMap;

#[derive(Default, Debug, Hash, PartialEq, Eq)]
pub struct LandingAudit {
    pub checked: usize,
    pub unsupported_starts: usize,
    pub unsupported_ends: usize,
    /// Indices into PrintPlan, one per line missing one or both contacts.
    pub unsupported_moves: Vec<usize>,
}

type XY = [f64; 2];
fn xy(p: Position) -> XY {
    [p[0] as f64, p[1] as f64]
}

struct Stroke {
    a: XY,
    b: XY,
    radius: f64,
    wall: bool,
}

impl Stroke {
    fn touches(&self, p: XY, radius: f64) -> bool {
        let reach = self.radius + radius;
        (0..2).all(|k| {
            p[k] > self.a[k].min(self.b[k]) - reach && p[k] < self.a[k].max(self.b[k]) + reach
        }) && crate::geometry::distance2(p, self.a, self.b) < reach * reach
    }
}

#[derive(Default)]
struct Layers {
    index: Option<usize>,
    below: Vec<Stroke>,
    here: Vec<Stroke>,
}

impl Layers {
    fn visit(&mut self, layer: usize) {
        if self.index == Some(layer) {
            return;
        }
        std::mem::swap(&mut self.below, &mut self.here);
        self.here.clear();
        if self.index.is_none_or(|i| i + 1 != layer) {
            self.below.clear();
        }
        self.index = Some(layer);
    }
    fn touches(&self, p: XY, radius: f64) -> bool {
        self.below.iter().any(|s| s.touches(p, radius))
            || self.here.iter().any(|s| s.wall && s.touches(p, radius))
    }
}

#[derive(Hash)]
pub(crate) struct CheckLandings;
impl Stage for CheckLandings {
    type Input = PrintPlan;
    type Output = LandingAudit;
    const NAME: &'static str = "Check spans";
    fn settings(&self) -> String {
        "Endpoint overlap · previous layer or an earlier wall on the same object".into()
    }
    fn run(&self, plan: &PrintPlan) -> Result<LandingAudit> {
        let mut out = LandingAudit::default();
        let mut layers = HashMap::<ObjectId, Layers>::new();
        for (i, (from, m)) in plan.segments().enumerate() {
            if m.kind == MoveKind::Travel {
                continue;
            }
            let history = layers.entry(m.object).or_default();
            history.visit(m.layer.0);
            let stroke = Stroke {
                a: xy(from),
                b: xy(m.to),
                radius: m.width_um as f64 / 2.,
                wall: matches!(m.kind, MoveKind::Wall { .. }),
            };
            if matches!(m.kind, MoveKind::Line(Fill::Bridge | Fill::InternalBridge)) {
                let start = history.touches(stroke.a, stroke.radius);
                let end = history.touches(stroke.b, stroke.radius);
                out.checked += 1;
                out.unsupported_starts += usize::from(!start);
                out.unsupported_ends += usize::from(!end);
                if !start || !end {
                    out.unsupported_moves.push(i);
                }
            }
            history.here.push(stroke);
        }
        Ok(out)
    }
    fn bytes(out: &LandingAudit) -> usize {
        size_of::<LandingAudit>() + out.unsupported_moves.capacity() * size_of::<usize>()
    }
}
