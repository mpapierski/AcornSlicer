//! Geometric endpoint contact, independent of bridge masks and the
//! direction chooser. Each bead is a swept disk of its commanded width.
use crate::{Fill, MoveKind, Point, Position, PrintPlan, geometry};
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

fn xy(p: Position) -> Point {
    [p[0], p[1]]
}

struct Stroke {
    a: Point,
    b: Point,
    width: i64,
    wall: bool,
}

impl Stroke {
    fn touches(&self, p: Point, width: i64) -> bool {
        geometry::point_in_capsule(p, [self.a, self.b], self.width + width)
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
    fn touches(&self, p: Point, width: i64) -> bool {
        self.below.iter().any(|s| s.touches(p, width))
            || self.here.iter().any(|s| s.wall && s.touches(p, width))
    }
}

#[derive(Hash)]
pub(crate) struct CheckLandings;
impl Stage for CheckLandings {
    type Input = PrintPlan;
    type Output = LandingAudit;
    const NAME: &'static str = "Check spans";
    const VERSION: u32 = 2;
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
                width: m.width_um,
                wall: m.kind.is_wall(),
            };
            if matches!(m.kind, MoveKind::Line(Fill::Bridge | Fill::InternalBridge)) {
                let start = history.touches(stroke.a, stroke.width);
                let end = history.touches(stroke.b, stroke.width);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_contact_at_the_open_capsule_boundary() {
        let bank = Stroke {
            a: [4000, 4000],
            b: [0, 1000],
            width: 240,
            wall: false,
        };
        // In floating point a distance of exactly 240 µm could count as less for this 3:4 bank,
        // depending on its direction.
        assert!(!bank.touches([1600, 2500], 240));
        assert!(bank.touches([1600, 2500], 241));

        // Beyond a finite track the distance to the round end matters,
        // even if the point is close to its extended centreline.
        for b in [[0, 0], [1000, 0]] {
            let segment = [[0, 0], b];
            assert!(!geometry::point_in_capsule([-3, 4], segment, 10));
            assert!(geometry::point_in_capsule([-3, 4], segment, 11));
        }
    }

    #[test]
    fn contact_products_can_exceed_a_single_word_at_the_cut_limit() {
        let a = [-100_000_000_000, -75_000_000_000];
        let b = [100_000_000_000, 75_000_000_000];
        // The 3:4 slope gives an exact normal distance of 4 × 10^9 µm.
        let p = [0, 5_000_000_000];
        for segment in [[a, b], [b, a]] {
            assert!(!geometry::point_in_capsule(p, segment, 8_000_000_000));
            assert!(geometry::point_in_capsule(p, segment, 8_000_000_001));
            assert!(!geometry::point_in_capsule(p, segment, 800));
        }
    }
}
