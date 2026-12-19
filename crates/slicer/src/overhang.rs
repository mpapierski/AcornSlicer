//! Split in object space, then link directed local segments to their
//! execution indices. Numeric speed edits only affect downstream rates.
mod split;
pub(crate) mod support;
use crate::{Branch, LayerStack, MoveKind, PrintPlan, Segment, SpeedSettings};
use mesh::{ObjectId, Plate};
use pipeline::{Artifact, Port, Result, Stage};
pub use split::WallBands;
pub(crate) use split::build;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum WallBand {
    /// Thousandths of the interpolated degree from 1 through 4.
    Partial(u16),
    /// Continuous straight unsupported run with a landing at each end.
    Span,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WallChange {
    pub index: usize,
    pub band: WallBand,
}

impl SpeedSettings {
    pub fn split_overhangs(&self) -> bool {
        self.overhang_wall_mm_s.is_some() && self.overhang_bands_mm_s != [0; 4]
    }
}

impl WallBand {
    /// A zero band inherits the ordinary wall rate. None of these
    /// settings can accelerate a wall beyond its ordinary request.
    pub fn request(self, normal: u32, bands: [u32; 4], unsupported: u32, bridge: u32) -> u32 {
        normal.min(match self {
            Self::Unsupported => unsupported,
            Self::Span => bridge,
            Self::Partial(value) => {
                let degree = usize::from(value.clamp(1000, 4000)) - 1000;
                let rate = |i: usize| {
                    match bands[i.min(3)] {
                        0 => normal,
                        n => n,
                    }
                    .min(normal) as u64
                };
                let k = degree / 1000;
                let f = (degree % 1000) as u64;
                ((rate(k) * (1000 - f) + rate(k + 1) * f) / 1000) as u32
            }
        })
    }
}

pub(crate) fn link(branches: &[Branch], plate: &Plate, print: &Port<PrintPlan>) -> Port<Vec<WallChange>> {
    let local = Port::gather(
        branches
            .iter()
            .map(|b| {
                let direct = b
                    .support
                    .as_ref()
                    .expect("wall contact checks")
                    .islands
                    .derive("Unsupported wall segments", |a| a.overhangs.clone());
                let limits = if let Some(bands) = &b.wall_bands {
                    bands.select("Local wall bands", |a| &a.limits)
                } else {
                    direct.context("No partial overhangs", |_, _| vec![])
                };
                direct.zip(&limits).all()
            })
            .collect(),
    );
    print.zip(&local).then(Locate {
        placements: crate::placements_um(branches, plate),
    })
}

// A seam or a transfer can interrupt an otherwise continuous shoulder.
// Check the *executed* run on each side before granting bridge speed.
fn continuous_landing(print: &PrintPlan, i: usize, from: crate::Position) -> bool {
    let wall = &print.moves[i];
    let [dx, dy] = [(wall.to[0] - from[0]) as f64, (wall.to[1] - from[1]) as f64];
    let length = dx.hypot(dy);
    let required = 2. * wall.width_um as f64 - 2.;
    for direction in [-1_isize, 1] {
        let start = if direction < 0 { from } else { wall.to };
        let mut j = i;
        let mut reached = 0.;
        while reached < required {
            let Some(k) = j.checked_add_signed(direction) else {
                return false;
            };
            let Some(m) = print.moves.get(k) else {
                return false;
            };
            if m.kind != wall.kind
                || m.layer != wall.layer
                || m.object != wall.object
                || m.width_um != wall.width_um
            {
                return false;
            }
            let p = if direction < 0 {
                let Some(start) = print.start_of(k) else {
                    return false;
                };
                start
            } else {
                m.to
            };
            let (x, y) = ((p[0] - start[0]) as f64, (p[1] - start[1]) as f64);
            let along = (dx * x + dy * y) * direction as f64 / length;
            // Check only the required part of a long adjacent move.
            let error = (dx * y - dy * x).abs() / length;
            if along <= reached || error * required.min(along) / along > 3. {
                return false;
            }
            reached = along;
            j = k;
        }
    }
    true
}

type LayerBands = (Artifact<Vec<Segment>>, Artifact<Vec<(Segment, WallBand)>>);
#[derive(Hash)]
struct Locate {
    placements: Vec<(ObjectId, [i64; 2])>,
}
impl Stage for Locate {
    type Input = (
        Artifact<PrintPlan>,
        Artifact<Vec<Artifact<LayerStack<LayerBands>>>>,
    );
    type Output = Vec<WallChange>;
    const NAME: &'static str = "Overhangs";
    fn settings(&self) -> String {
        "Partial walls, straight spans and unsupported moves in print order".into()
    }
    fn run(&self, (print, layers): &Self::Input) -> Result<Self::Output> {
        let objects = self
            .placements
            .iter()
            .zip(layers.iter())
            .map(|(&(id, xy), stack)| (id, (xy, stack)))
            .collect::<BTreeMap<_, _>>();
        let mut indices = Vec::new();
        let mut found = [0; 2];
        for (i, (from, m)) in print.segments().enumerate() {
            if !matches!(m.kind, MoveKind::Wall { .. }) {
                continue;
            }
            let &([x, y], stack) = objects.get(&m.object).ok_or("Missing wall geometry")?;
            let (free, limits) = &**stack.get(m.layer.0).ok_or("Missing wall layer")?;
            let segment = [[from[0] - x, from[1] - y], [m.to[0] - x, m.to[1] - y]];
            let unsupported = free.binary_search(&segment).is_ok();
            let class = limits
                .binary_search_by_key(&segment, |&(s, _)| s)
                .ok()
                .map(|k| limits[k].1);
            found[0] += usize::from(unsupported);
            found[1] += usize::from(class.is_some());
            // Recheck actual footprints after integer rounding and splitting.
            // A classified straight span keeps its separate landing policy.
            let band = match (class, unsupported) {
                (Some(WallBand::Span), _) if continuous_landing(print, i, from) => WallBand::Span,
                (Some(WallBand::Span), _) => WallBand::Unsupported,
                (_, true) => WallBand::Unsupported,
                (Some(band), false) => band,
                (None, false) => continue,
            };
            indices.push(WallChange { index: i, band });
        }
        let mut expected = [0; 2];
        for layer in layers.iter().flat_map(|s| s.iter()) {
            expected[0] += layer.0.len();
            expected[1] += layer.1.len();
        }
        if found != expected {
            return Err("Wall support geometry disagrees with motion".into());
        }
        Ok(indices)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<WallChange>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_speed_requires_executed_shoulders_even_across_split_moves() {
        let wall = |x| crate::Move {
            to: [x, 0, 400],
            kind: MoveKind::Wall { depth: 0 },
            width_um: 420,
            height_um: 200,
            object: ObjectId(1),
            layer: crate::LayerId(1),
        };
        let mut p = PrintPlan {
            start: Some([0, 0, 400]),
            moves: vec![wall(700), wall(900), wall(5000), wall(5150), wall(6000)],
            ..Default::default()
        };
        let from = p.moves[1].to;
        assert!(continuous_landing(&p, 2, from));
        p.moves[0].kind = MoveKind::Travel;
        assert!(!continuous_landing(&p, 2, from));
        p.moves[0] = wall(700);
        p.moves[3].to[1] = 60;
        assert!(!continuous_landing(&p, 2, from));
        p.moves[3] = wall(5150);
        p.moves.pop();
        assert!(!continuous_landing(&p, 2, from));
    }
}
