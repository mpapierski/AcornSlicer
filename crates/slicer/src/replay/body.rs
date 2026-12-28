//! The moves of the body, one after the other, whatever lines and arcs the listing has.
use super::{Blocks, Frame, Gcode, Replayed, Sample, SampleKind, Section, xyz};
use crate::PrintPlan;
use pipeline::Artifact;
use std::f64::consts::TAU;

/// How far Studio fits arcs to sparse infill, and what rounding adds, in micrometres.
const SPARSE_FIT_UM: u32 = 40;
const ROUNDING_UM: u32 = 5;

/// Only retain body blocks and their source positions. An edit after
/// the last model command leaves the physical audit reusable.
#[derive(Hash)]
pub(super) struct Body {
    pub blocked: bool,
    blocks: Vec<Block>,
    /// Studio's way from the last path, which is not in the plan.
    departure: Vec<(usize, Artifact<Replayed>)>,
    /// The lines that name another feature, and whether it is a wall.
    features: Vec<(usize, bool)>,
}

#[derive(Hash)]
struct Block {
    line: usize,
    replayed: Artifact<Replayed>,
    /// The moves that the plan has for the arcs, with the index of their line.
    arcs: Vec<(usize, Vec<Piece>)>,
}

/// A part of an arc.
#[derive(Hash)]
struct Piece {
    sample: Sample,
    /// How long it is along the arc.
    along_nm: i64,
}

/// One move, or one change of the filament.
pub(super) struct Action<'a> {
    pub line: usize,
    pub from: Option<[i64; 3]>,
    pub sample: &'a Sample,
    /// On an arc, how far the nozzle goes along it.
    pub along_nm: Option<i64>,
    /// Whether the line goes on with the next move.
    pub open: bool,
}

type Listing = (Artifact<Gcode>, Artifact<Blocks<Replayed>>);

/// How far the points of a path can be from an arc, with walls of this resolution.
pub(super) fn fit_um(resolution_um: u32) -> u32 {
    resolution_um.max(SPARSE_FIT_UM)
}

/// The points of a path are as far from the arcs through them as the resolution of the walls.
pub(super) fn expand(
    (listing, print): &(Artifact<Listing>, Artifact<PrintPlan>),
    resolution_um: u32,
) -> Body {
    let (code, replayed) = &**listing;
    let mut line = 0;
    let (mut blocks, mut departure, mut features) = (Vec::new(), Vec::new(), Vec::new());
    let tolerance_nm = f64::from(1000 * (fit_um(resolution_um) + ROUNDING_UM));
    let mut plan = Plan { print, next: 0, tolerance_nm };
    for block in replayed.iter() {
        let section = super::section(code, line);
        if section == Section::Frame(Frame::Departure) {
            departure.push((line, block.clone()));
        }
        if section == Section::Body {
            let mut at = xyz(&block.before);
            let mut arcs = Vec::new();
            for (i, sample) in block.samples.iter().enumerate() {
                let Some(sample) = sample else { continue };
                match sample.kind {
                    SampleKind::Comment => {
                        let feature = code.line(line + i).and_then(|line| line.strip_prefix("; FEATURE: "));
                        features.extend(feature.map(|name| (line + i, name.ends_with(" wall"))));
                    }
                    SampleKind::Spatial | SampleKind::Faint => plan.next += 1,
                    SampleKind::Arc { center_nm, clockwise } => {
                        arcs.push((i, plan.along(at, sample, center_nm, clockwise)));
                    }
                    _ => {}
                }
                at = sample.xyz_nm;
            }
            blocks.push(Block { line, replayed: block.clone(), arcs });
        }
        line += block.samples.len();
    }
    Body { blocked: !code.diagnostics.is_empty(), blocks, departure, features }
}

struct Plan<'a> {
    print: &'a PrintPlan,
    /// The move after those of the lines so far.
    next: usize,
    tolerance_nm: f64,
}

impl Plan<'_> {
    /// The planned moves up to the end of an arc, if all of them follow it. Otherwise a
    /// straight move to its end, which cannot match the plan.
    fn along(
        &mut self,
        from: Option<[i64; 3]>,
        arc: &Sample,
        [i, j]: [i64; 2],
        clockwise: bool,
    ) -> Vec<Piece> {
        let length = from.zip(arc.xyz_nm).map_or(0., |(from, end)| arc_nm(from, end, [i, j], clockwise));
        let points = from.and_then(|from| {
            let end = arc.xyz_nm?;
            self.follow(from, end, [i, j], clockwise).or_else(|| self.beside(from, end, [i, j]))
        });
        let points = points.unwrap_or_else(|| arc.xyz_nm.map(|end| (end, 1.)).into_iter().collect());
        self.next += points.len().max(1);
        let total = arc.delta_nm.unwrap_or(0) as f64;
        let (mut spent, mut gone) = (0, 0);
        let part = |of: f64, share: f64, before: &mut i64| {
            let until = (of * share).round() as i64;
            until - std::mem::replace(before, until)
        };
        let piece = |(xyz, share): ([i64; 3], f64)| {
            let delta = part(total, share, &mut spent);
            let sample = Sample {
                kind: if delta == 0 { SampleKind::Faint } else { SampleKind::Spatial },
                xyz_nm: Some(xyz),
                delta_nm: arc.delta_nm.map(|_| delta),
                feed_milli: arc.feed_milli,
            };
            Piece { sample, along_nm: part(length, share, &mut gone) }
        };
        points.into_iter().map(piece).collect()
    }

    /// The planned moves up to the end of an arc that is so small that it stays on the line,
    /// whatever way it takes. Studio sometimes turns such arcs the other way.
    fn beside(
        &self,
        from: [i64; 3],
        end: [i64; 3],
        [i, j]: [i64; 2],
    ) -> Option<Vec<([i64; 3], f64)>> {
        let radius = ((from[0] - i) as f64).hypot((from[1] - j) as f64);
        if radius > super::STILL_RADIUS_NM.max(4. * self.tolerance_nm) {
            return None;
        }
        let start = self.print.start_of(self.next)?;
        let mut out = Vec::new();
        for m in &self.print.moves[self.next..] {
            let to: [i64; 3] = std::array::from_fn(|k| from[k] + (m.to[k] - start[k]) * 1000);
            let away = ((to[0] - i) as f64).hypot((to[1] - j) as f64) - radius;
            if away.abs() > self.tolerance_nm || to[2] != from[2] {
                return None;
            }
            out.push(to);
            if to == end {
                let count = out.len() as f64;
                let share = |(n, to)| (to, (n + 1) as f64 / count);
                return Some(out.into_iter().enumerate().map(share).collect());
            }
        }
        None
    }

    /// Ends of the moves and the shares of the turn that they complete.
    fn follow(
        &self,
        from: [i64; 3],
        end: [i64; 3],
        [i, j]: [i64; 2],
        clockwise: bool,
    ) -> Option<Vec<([i64; 3], f64)>> {
        let start = match self.next {
            0 => self.print.start?,
            next => self.print.moves.get(next - 1)?.to,
        };
        let about = |[x, y, _]: [i64; 3]| [(x - i) as f64, (y - j) as f64];
        let angle = |[x, y]: [f64; 2]| if clockwise { -y.atan2(x) } else { y.atan2(x) };
        let first = about(from);
        let radius = first[0].hypot(first[1]);
        let slack = self.tolerance_nm / radius;
        let mut turned = 0_f64;
        let mut out = Vec::new();
        for m in self.print.moves.get(self.next..)? {
            let to: [i64; 3] = std::array::from_fn(|k| from[k] + (m.to[k] - start[k]) * 1000);
            let at = about(to);
            if (at[0].hypot(at[1]) - radius).abs() > self.tolerance_nm {
                return None;
            }
            let mut turn = (angle(at) - angle(first)).rem_euclid(TAU);
            if to == end && to[..2] == from[..2] {
                turn = TAU;
            } else if turn > TAU - slack && turned < TAU / 2. {
                // Beside the start.
                turn = 0.;
            }
            // Points may be slightly out of step with the arc, but never go back along it.
            if turn < turned - slack {
                return None;
            }
            turned = turn.max(turned);
            out.push((to, turned));
            if to == end {
                out.iter_mut().for_each(|(_, turn)| *turn /= turned);
                return (turned > 0.).then_some(out);
            }
        }
        None
    }
}

/// How far the nozzle goes on an arc. One that ends where it starts is a circle.
fn arc_nm(from: [i64; 3], end: [i64; 3], [i, j]: [i64; 2], clockwise: bool) -> f64 {
    let about = |[x, y, _]: [i64; 3]| [(x - i) as f64, (y - j) as f64];
    let ([x, y], [u, v]) = (about(from), about(end));
    let turn = if from[..2] == end[..2] {
        TAU
    } else {
        let turn = v.atan2(u) - y.atan2(x);
        (if clockwise { -turn } else { turn }).rem_euclid(TAU)
    };
    x.hypot(y) * turn
}

impl Body {
    /// Whether a line belongs to a wall, by what the listing says before it.
    pub fn is_wall(&self, line: usize) -> bool {
        let before = self.features.partition_point(|&(at, _)| at < line);
        self.features[..before].last().is_some_and(|&(_, wall)| wall)
    }

    /// The lines after the last deposit.
    pub fn departure(&self) -> impl Iterator<Item = (usize, &Option<Sample>)> {
        self.departure.iter().flat_map(|(line, block)| (*line..).zip(&block.samples))
    }

    /// Everything that moves the nozzle or the filament, in order.
    pub fn actions(&self) -> impl Iterator<Item = Action<'_>> {
        self.blocks.iter().flat_map(|block| {
            let mut at = xyz(&block.replayed.before);
            let mut arcs = block.arcs.iter().peekable();
            let samples = block.replayed.samples.iter().enumerate();
            samples.flat_map(move |(i, sample)| {
                let line = block.line + i;
                let arc = arcs.next_if(|(k, _)| *k == i).map(|(_, pieces)| pieces.as_slice());
                let count = arc.map_or(1, <[_]>::len);
                let pieces = arc.unwrap_or_default().iter().map(|p| (&p.sample, Some(p.along_nm)));
                let straight = sample.iter().filter(|_| arc.is_none()).map(|sample| (sample, None));
                let actions: Vec<_> = pieces
                    .chain(straight)
                    .enumerate()
                    .filter(|(_, (s, _))| {
                        use SampleKind::{Faint, Filament, Spatial, Still};
                        matches!(s.kind, Spatial | Faint | Still | Filament)
                    })
                    .map(|(k, (sample, along_nm))| {
                        let from = std::mem::replace(&mut at, sample.xyz_nm);
                        Action { line, from, sample, along_nm, open: k + 1 < count }
                    })
                    .collect();
                actions
            })
        })
    }
}
