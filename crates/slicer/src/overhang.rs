//! Split in object space, then link directed local segments to their
//! execution indices. Numeric speed edits only affect downstream rates.
mod beads;
pub use beads::WallBeads;
pub(crate) use beads::WallStrand;
mod seams;
pub use seams::WallTransitions;
pub(crate) use seams::{SeamContours, Transitions};
mod split;
pub(crate) mod support;
use crate::{Branch, MoveKind, OptionKey, Planning, PrintPlan, Segment, Speed, SpeedSettings};
use pipeline::{Artifact, Node, Port, Result, Stage};
pub use split::WallBands;
pub(crate) use split::build;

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
        self.overhang_wall_mm_s.is_some() && self.overhang_bands_mm_s != [Speed::ZERO; 4]
    }
}

impl WallBand {
    /// In mm/s. A zero band inherits the ordinary wall rate. None of these
    /// settings can accelerate a wall beyond its ordinary request.
    pub fn request(self, normal: f64, bands: [Speed; 4], unsupported: Speed, bridge: Speed) -> f64 {
        normal.min(match self {
            Self::Unsupported => unsupported.mm_s(),
            Self::Span => bridge.mm_s(),
            Self::Partial(value) => {
                let degree = usize::from(value.clamp(1000, 4000)) - 1000;
                let rate = |i: usize| match bands[i.min(3)] {
                    Speed::ZERO => normal,
                    band => band.mm_s().min(normal),
                };
                let k = degree / 1000;
                let f = (degree % 1000) as f64;
                (rate(k) * (1000. - f) + rate(k + 1) * f) / 1000.
            }
        })
    }
}

/// `detect_overhang_wall` decides which of these stages of our own there are, and so what the
/// others get. They read it on or off, or nothing would tell why a wall is another one.
pub(crate) fn declare(
    branches: &[Branch],
    plate: &Node,
    planning: Planning,
    reads: &mut crate::reads::Reads,
) {
    let detects = planning.bridges.enabled && planning.classic.is_some();
    let walled = branches.iter().filter(|b| detects && b.strength.walls > 0);
    for b in walled {
        let nodes = [
            Some(plate),
            b.wall_transitions.as_ref().map(|p| &*p.node),
            b.wall_contours.as_ref().map(|p| &*p.node),
            b.seam_contours.as_ref().map(|p| &*p.node),
            b.seams.as_ref().map(|s| &*s.candidates.node),
            b.wall_bands.as_ref().map(|p| &*p.node),
            Some(&*b.wall_starts.node),
            b.wall_beads.as_ref().map(|p| &*p.node),
            b.support.as_ref().map(|s| &*s.islands.node),
            b.infill_crossings.as_ref().map(|p| &*p.node),
            b.infill_links.as_ref().map(|p| &*p.node),
        ];
        nodes.into_iter().flatten().for_each(|node| reads.also(node, &[OptionKey::OverhangWalls]));
    }
}

pub(crate) fn link(
    branches: &[Branch],
    placements: &Port<Vec<crate::Placement>>,
    print: &Port<PrintPlan>,
) -> Port<Vec<WallChange>> {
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
                let limits = b.wall_starts.select("Deposited wall bands", |a| &a.limits);
                direct.zip(&limits).all()
            })
            .collect(),
    );
    print.zip(&placements.zip(&local)).then(Locate)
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
            if m.kind.wall_depth() != wall.kind.wall_depth()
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
struct Locate;
impl Stage for Locate {
    type Input = (Artifact<PrintPlan>, Artifact<crate::PlacedLayers<LayerBands>>);
    type Output = Vec<WallChange>;
    const NAME: &'static str = "Overhangs";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Partial walls, straight spans and unsupported moves in print order".into()
    }
    fn run(&self, (print, layers): &Self::Input) -> Result<Self::Output> {
        let objects = crate::placed_layers(layers)?;
        let mut indices = Vec::new();
        let mut found = [0; 2];
        for (i, (from, m)) in print.segments().enumerate() {
            if !m.kind.is_wall() {
                continue;
            }
            let &([x, y], stack) = objects.get(&m.object).ok_or("Missing wall geometry")?;
            let (free, limits) = &**stack.get(m.layer.0).ok_or("Missing wall layer")?;
            let segment = [[from[0] - x, from[1] - y], [m.to[0] - x, m.to[1] - y]];
            let unsupported = free.binary_search(&segment).is_ok()
                || (m.kind == MoveKind::Line(crate::Fill::ThinWall)
                    && free.binary_search(&[segment[1], segment[0]]).is_ok());
            let class = limits
                .binary_search_by_key(&segment, |&(s, _)| s)
                .ok()
                .map(|k| limits[k].1);
            found[0] += usize::from(unsupported);
            found[1] += usize::from(class.is_some());
            // Recheck actual footprints after integer rounding and splitting.
            // A nozzle overhang may still touch a landing along part of
            // its length. Require a clear gap and both executed shoulders.
            let band = match (class, unsupported) {
                (Some(WallBand::Span), true) if continuous_landing(print, i, from) => {
                    WallBand::Span
                }
                (Some(WallBand::Span), _) => WallBand::Unsupported,
                (_, true) => WallBand::Unsupported,
                (Some(band), false) => band,
                (None, false) => continue,
            };
            indices.push(WallChange { index: i, band });
        }
        let mut expected = [0; 2];
        for layer in layers.1.iter().flat_map(|s| s.iter()) {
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
            object: mesh::ObjectId(1),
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
