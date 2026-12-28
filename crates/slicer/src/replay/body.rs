//! The moves of the body, one after the other, whatever lines and arcs the listing has.
use super::{Blocks, Frame, Gcode, Replayed, Sample, SampleKind, Section, xyz};
use crate::PrintPlan;
use pipeline::{Artifact, Result, Stage};
use std::f64::consts::TAU;

/// How far Studio fits arcs to sparse infill, and what rounding adds, in micrometres.
const SPARSE_FIT_UM: u32 = 40;
const ROUNDING_UM: u32 = 5;

/// What the lines of the body say beyond their own samples.
#[derive(Default, Hash)]
pub(super) struct Unrolled {
    blocked: bool,
    /// The first line of each block of the body.
    body: Vec<usize>,
    /// Studio's way from the last path, which is not in the plan.
    departure: Vec<usize>,
    /// The lines with arcs, each with the end of its part of `pieces`.
    arcs: Vec<(usize, usize)>,
    pieces: Vec<Piece>,
    /// The lines that name another feature.
    features: Vec<(usize, Box<str>)>,
}

/// A move that the plan has for an arc: its end, its part of the filament and how long it is along
/// the arc, in nanometres.
#[derive(Hash)]
struct Piece {
    to: [i64; 3],
    filament: i64,
    along: i64,
}

impl Piece {
    fn of(&self, arc: &Sample) -> Sample {
        Sample {
            kind: if self.filament == 0 { SampleKind::Faint } else { SampleKind::Spatial },
            xyz_nm: Some(self.to),
            delta_nm: arc.delta_nm.map(|_| self.filament),
            ..*arc
        }
    }
}

/// The points of a path are as far from the arcs through them as the resolution of the walls.
#[derive(Hash)]
pub(super) struct Unroll {
    tolerance_um: u32,
}

impl Unroll {
    pub fn new(resolution_um: u32) -> Self {
        Self { tolerance_um: resolution_um.max(SPARSE_FIT_UM) + ROUNDING_UM }
    }
}

type Listing = (Artifact<Gcode>, Artifact<Blocks<Replayed>>);

impl Stage for Unroll {
    type Input = (Artifact<Listing>, Artifact<PrintPlan>);
    type Output = Unrolled;
    const NAME: &'static str = "Body replay";
    fn settings(&self) -> String {
        format!("Arcs as the moves of the plan within {} µm", self.tolerance_um)
    }
    fn run(&self, (listing, print): &Self::Input) -> Result<Unrolled> {
        let (code, replayed) = &**listing;
        let mut line = 0;
        let mut plan = Plan { print, next: 0, tolerance_nm: f64::from(1000 * self.tolerance_um) };
        let mut out = Unrolled { blocked: !code.diagnostics.is_empty(), ..Unrolled::default() };
        for block in replayed.iter() {
            let section = super::section(code, line);
            if section == Section::Frame(Frame::Departure) {
                out.departure.push(line);
            }
            if section == Section::Body {
                out.body.push(line);
                let mut at = xyz(&block.before);
                for (i, sample) in block.samples.iter().enumerate() {
                    let Some(sample) = sample else { continue };
                    match sample.kind {
                        SampleKind::Comment => {
                            let feature = code.line(line + i).and_then(|line| line.strip_prefix("; FEATURE: "));
                            out.features.extend(feature.map(|name| (line + i, name.into())));
                        }
                        SampleKind::Spatial | SampleKind::Faint => plan.next += 1,
                        SampleKind::Arc { center_nm, clockwise } => {
                            out.pieces.extend(plan.along(at, sample, center_nm, clockwise));
                            out.arcs.push((line + i, out.pieces.len()));
                        }
                        _ => {}
                    }
                    at = sample.xyz_nm;
                }
            }
            line += block.samples.len();
        }
        Ok(out)
    }
    fn bytes(out: &Unrolled) -> usize {
        size_of::<Unrolled>()
            + (out.body.capacity() + out.departure.capacity()) * size_of::<usize>()
            + out.arcs.capacity() * size_of::<(usize, usize)>()
            + out.pieces.capacity() * size_of::<Piece>()
            + out.features.capacity() * size_of::<(usize, Box<str>)>()
            + out.features.iter().map(|(_, name)| name.len()).sum::<usize>()
    }
}

/// Only retain body blocks and their source positions. An edit after
/// the last model command leaves the physical audit reusable. The blocks
/// stay those of the replay, so that nothing is twice in the cache.
#[derive(Hash)]
pub(super) struct Body {
    unrolled: Artifact<Unrolled>,
    /// The first line of each block.
    blocks: Vec<(usize, Artifact<Replayed>)>,
    departure: Vec<(usize, Artifact<Replayed>)>,
}

/// One move, or one change of the filament.
pub(super) struct Action {
    pub line: usize,
    pub from: Option<[i64; 3]>,
    pub sample: Sample,
    /// On an arc, how far the nozzle goes along it.
    pub along_nm: Option<i64>,
    /// Whether the line goes on with the next move.
    pub open: bool,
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
        let piece = |(to, share): ([i64; 3], f64)| Piece {
            to,
            filament: part(total, share, &mut spent),
            along: part(length, share, &mut gone),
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
    pub fn new(unrolled: &Artifact<Unrolled>, replayed: &Blocks<Replayed>) -> Self {
        let mut end = 0;
        let starts = replayed.iter().map(|block| {
            let start = end;
            end += block.samples.len();
            (start, block)
        });
        let (mut blocks, mut departure) = (Vec::new(), Vec::new());
        for (line, block) in starts {
            for (lines, own) in [(&unrolled.body, &mut blocks), (&unrolled.departure, &mut departure)] {
                if lines.binary_search(&line).is_ok() {
                    own.push((line, block.clone()));
                }
            }
        }
        Self { unrolled: unrolled.clone(), blocks, departure }
    }

    /// Whether the listing was refused, so that there is nothing to check.
    pub fn blocked(&self) -> bool {
        self.unrolled.blocked
    }

    /// What the listing says that a line belongs to, if it says so at all.
    pub fn feature(&self, line: usize) -> Option<&str> {
        let features = &self.unrolled.features;
        let before = features.partition_point(|&(at, _)| at < line);
        features[..before].last().map(|(_, name)| &**name)
    }

    /// The lines after the last deposit.
    pub fn departure(&self) -> impl Iterator<Item = (usize, &Option<Sample>)> {
        self.departure.iter().flat_map(|(line, block)| (*line..).zip(&block.samples))
    }

    /// Everything that moves the nozzle or the filament, in order.
    pub fn actions(&self) -> impl Iterator<Item = Action> {
        let Unrolled { arcs, pieces, .. } = &*self.unrolled;
        self.blocks.iter().flat_map(move |(first, block)| {
            let mut at = xyz(&block.before);
            let mut next = arcs.partition_point(|(line, _)| line < first);
            let samples = (*first..).zip(&block.samples);
            samples.flat_map(move |(line, sample)| {
                let mut act = |sample: Sample, along_nm, open| {
                    use SampleKind::{Faint, Filament, Spatial, Still};
                    matches!(sample.kind, Spatial | Faint | Still | Filament).then(|| {
                        let from = std::mem::replace(&mut at, sample.xyz_nm);
                        Action { line, from, sample, along_nm, open }
                    })
                };
                let Some(sample) = sample else { return Vec::new() };
                let arc = arcs.get(next).filter(|&&(arc, _)| arc == line);
                let Some(&(_, end)) = arc else { return act(*sample, None, false).into_iter().collect() };
                let start = next.checked_sub(1).map_or(0, |before| arcs[before].1);
                next += 1;
                let pieces = pieces[start..end].iter().enumerate();
                pieces
                    .filter_map(|(i, piece)| act(piece.of(sample), Some(piece.along), start + i + 1 < end))
                    .collect()
            })
        })
    }
}
