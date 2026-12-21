// SPDX-License-Identifier: AGPL-3.0-only
use super::{
    WallBand,
    support::{Axis, Boundary, Outline, Reach, union},
};
use crate::{
    LayerPort, Regions, Segment, Wall, WallPaths,
    planning::LayerPaths,
    stages::path_bytes,
    validation::islands::{
        collect,
        contact::{Stroke, contacts},
    },
};
use pipeline::{Artifact, Boundary as Padding, Result, Stage, Window};
use std::ops::Range;

/// Final wall starts and order are resolved after splitting. Each directed
/// segment occurs at most once in the sorted list of local rate inputs.
#[derive(Hash)]
pub struct WallBands {
    pub walls: Artifact<WallPaths>,
    pub limits: Artifact<Vec<(Segment, WallBand)>>,
    pub splits: usize,
}

#[derive(Hash)]
struct Split {
    nozzle_um: u32,
    detect: bool,
}

pub(crate) fn build(
    walls: &LayerPort<WallPaths>,
    raw: Option<&LayerPort<WallPaths>>,
    contours: Option<&LayerPort<crate::WallContours>>,
    paths: &LayerPort<LayerPaths>,
    regions: &LayerPort<Regions>,
    nozzle_um: u32,
) -> LayerPort<WallBands> {
    let below = paths
        .zip(regions)
        .window(-1..=-1, Padding::Empty)
        .expect("previous layer");
    let curves = match (raw, contours) {
        (Some(_), Some(c)) => c.select("Wall curve intervals", |v| &v.curves),
        _ => walls.context("No curved support spans", |_, _| Vec::new()),
    };
    walls.zip(&raw.unwrap_or(walls).zip(&curves)).zip(&below).map(Split {
        nozzle_um,
        detect: raw.is_some(),
    })
}

type Source = (Artifact<WallPaths>, Artifact<Vec<crate::WallCurve>>);
type Prior = (Artifact<LayerPaths>, Artifact<Regions>);

impl Stage for Split {
    type Input = (
        Artifact<(Artifact<WallPaths>, Artifact<Source>)>,
        Artifact<Window<Prior>>,
    );
    type Output = WallBands;
    const NAME: &'static str = "Wall bands";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!(
            "{}bead contact · {:.2} mm nozzle",
            if self.detect {
                "Original contour · nozzle reach and "
            } else {
                "Previous footprint and "
            },
            self.nozzle_um as f64 / 1000.
        )
    }
    fn run(&self, (pair, previous): &Self::Input) -> Result<WallBands> {
        let (walls, inputs) = &**pair;
        let (raw, curves) = &**inputs;
        let mut curves = curves.iter().peekable();
        let Some(prior) = previous.at(-1) else {
            return Ok(WallBands {
                walls: walls.clone(),
                limits: Artifact::default(),
                splits: 0,
            });
        };
        if self.nozzle_um == 0 {
            return Err("Wall support needs a positive nozzle diameter".into());
        }
        let mut strokes = Vec::new();
        for wall in &walls.loops {
            for (&a, &b) in wall.points.iter().zip(wall.points.iter().cycle().skip(1)) {
                if a == b || wall.width_um <= 0 {
                    return Err("Invalid wall segment before splitting".into());
                }
                strokes.push(Stroke::new([a, b], wall.width_um));
            }
        }
        let count = strokes.len();
        let axes: Vec<_> = strokes.iter().map(|s| Axis::new(s.ends)).collect();
        collect(&prior.0, &mut strokes);
        let mut supported = vec![Vec::new(); count];
        contacts(&strokes, count, |i, j| {
            if j < count {
                return;
            }
            let radius = (strokes[i].width + strokes[j].width) as f64 / 2.;
            if let Some(interval) = axes[i].interval(strokes[j].ends, radius) {
                supported[i].push(interval);
            }
        });
        if raw.loops.len() != walls.loops.len() {
            return Err("Wall loop count changed during simplification".into());
        }
        let reach = self
            .detect
            .then(|| Reach::new(&prior.1, self.nozzle_um))
            .transpose()?;
        let outline = Outline::new(&prior.1);
        let mut loops = Vec::with_capacity(walls.loops.len());
        let mut limits = Vec::new();
        let mut index = 0;
        let mut splits = 0;
        for (id, (wall, original)) in walls.loops.iter().zip(&raw.loops).enumerate() {
            let mut source = crate::geometry::edges(&original.points);
            let mut points = Vec::with_capacity(wall.points.len());
            let mut curve_end = 0;
            for local in 0..wall.points.len() {
                if let Some(reach) = &reach
                    && let Some(curve) = curves.next_if(|c| c.wall == id && c.output.start == local)
                {
                    curve_end = curve.output.end;
                    let range = index..index + curve.output.len();
                    reach.restrict_curve(
                        &mut source,
                        &original.points,
                        curve,
                        &wall.points,
                        &axes[range.clone()],
                        &mut supported[range],
                    )?;
                }
                let edge = strokes[index].ends;
                let axis = &axes[index];
                let contact = &mut supported[index];
                union(contact);
                let covered = reach
                    .as_ref()
                    .filter(|_| local >= curve_end)
                    .map(|r| r.supported(edge, axis, &mut source, contact))
                    .transpose()?;
                let boundary = outline.local(edge, wall.width_um, self.nozzle_um);
                let pieces = divide(
                    axis,
                    covered.as_deref().unwrap_or(contact),
                    &boundary,
                    wall.width_um as f64,
                );
                let mut from = edge[0];
                for (i, piece) in pieces.iter().enumerate() {
                    let end = if i + 1 == pieces.len() {
                        edge[1]
                    } else {
                        axis.at(piece.end).map(|v| v.round() as i64)
                    };
                    if from == end {
                        return Err("Collapsed wall split".into());
                    }
                    points.push(from);
                    if let Some(band) = piece.band {
                        limits.push(([from, end], band));
                    }
                    from = end;
                }
                index += 1;
            }
            if reach.is_some() && source.next().is_some() {
                return Err("Unused original wall edges after simplification".into());
            }
            splits += points.len() - wall.points.len();
            loops.push(Wall {
                points,
                width_um: wall.width_um,
                depth: wall.depth,
            });
        }
        if curves.next().is_some() {
            return Err("Unused wall curve after overhang classification".into());
        }
        limits.sort_unstable_by_key(|&(seg, _)| seg);
        let walls = if splits == 0 {
            walls.clone()
        } else {
            Artifact::new(WallPaths { loops })
        };
        Ok(WallBands {
            walls,
            limits: Artifact::new(limits),
            splits,
        })
    }
    fn bytes(out: &WallBands) -> usize {
        let bytes = if out.splits > 0 { path_bytes(&out.walls) } else { 0 };
        size_of::<WallBands>() + bytes + out.limits.capacity() * size_of::<(Segment, WallBand)>()
    }
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    end: f64,
    band: Option<WallBand>,
}

// This floor applies only to added subdivisions. Original short facets
// retain both endpoints. Tiny gaps borrow length from their neighbours.
const MIN_SPLIT: f64 = 100.;
fn append(pieces: &mut Vec<Piece>, end: f64, band: Option<WallBand>) {
    if let Some(last) = pieces.last_mut()
        && last.band == band
    {
        last.end = end;
    } else {
        pieces.push(Piece { end, band });
    }
}

fn divide(axis: &Axis, contact: &[Range<f64>], boundary: &Boundary, width: f64) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut end = 0.;
    let mut landing = 0.;
    for (i, original) in contact.iter().enumerate() {
        // Enlarge tiny gaps locally instead of slowing an arbitrarily
        // long adjacent wall. Never turn a narrow contact into a landing.
        let mut span = original.clone();
        let before = i.checked_sub(1).map_or(0., |k| contact[k].end);
        let after = contact.get(i + 1).map_or(axis.length, |s| s.start);
        if span.start > 0. {
            span.start += (MIN_SPLIT - (span.start - before)).max(0.) / if i == 0 { 1. } else { 2. };
            // A neighbouring sliver can disappear entirely. Its half of
            // the margin then has to fit before the original endpoint.
            span.start = span.start.max(MIN_SPLIT);
        }
        if span.end < axis.length {
            span.end -=
                (MIN_SPLIT - (after - span.end)).max(0.) / if i + 1 == contact.len() { 1. } else { 2. };
            span.end = span.end.min(axis.length - MIN_SPLIT);
        }
        if span.end - span.start < MIN_SPLIT && !(span.start == 0. && span.end == axis.length) {
            continue;
        }
        if span.start > end {
            // Reserve bridge speed for an open interval entirely inside
            // this straight chord, with substantial material on each side.
            let gap = span.start - end;
            let bridge = end == before
                && span.start == original.start
                && gap >= 2. * width
                && landing >= 2. * width
                && span.end - span.start >= 2. * width
                && boundary.degree(axis.at(end - width)) == 0
                && boundary.degree(axis.at(span.start + width)) == 0;
            append(
                &mut pieces,
                span.start,
                Some(if bridge {
                    WallBand::Span
                } else {
                    WallBand::Unsupported
                }),
            );
        }
        classify(axis, &span, boundary, &mut pieces);
        end = span.end;
        landing = end - span.start;
    }
    if end < axis.length {
        append(&mut pieces, axis.length, Some(WallBand::Unsupported));
    }
    pieces
}

// Only sample supported intervals, in cells at least 0.10 mm long. Two
// samples per cell give a maximum spacing of 0.10 mm on this plate.
// Keep the highest degree in a continuous band of neighbouring cells.
fn classify(axis: &Axis, span: &Range<f64>, boundary: &Boundary, out: &mut Vec<Piece>) {
    let count = ((span.end - span.start) / MIN_SPLIT).floor().clamp(1., 4096.) as usize;
    let step = (span.end - span.start) / count as f64;
    let mut degree = 0;
    for i in 0..count {
        let pos = span.start + i as f64 * step;
        let next = boundary
            .degree(axis.at(pos + 0.25 * step))
            .max(boundary.degree(axis.at(pos + 0.75 * step)));
        if i > 0 && next / 1000 != degree / 1000 {
            append(out, pos, (degree > 0).then_some(WallBand::Partial(degree)));
            degree = 0;
        }
        degree = degree.max(next);
    }
    append(out, span.end, (degree > 0).then_some(WallBand::Partial(degree)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_tiny_gaps_slow_and_local_without_inventing_landings() {
        let edge = [[0, 0], [15000, 0]];
        let axis = Axis::new(edge);
        let boundary = Outline::new(&vec![vec![
            [-1000, -1000],
            [16000, -1000],
            [16000, 1000],
            [-1000, 1000],
        ]])
        .local(edge, 420, 400);
        let parts = divide(&axis, &[0.0..7490., 7510.0..15000.], &boundary, 420.);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].band, Some(WallBand::Unsupported));
        assert_eq!(parts[1].end - parts[0].end, 100.);
        assert_eq!(parts[2].band, None);
        let trimmed = divide(
            &axis,
            &[0.0..20., 32.0..14968., 14980.0..15000.],
            &boundary,
            420.,
        );
        assert_eq!(trimmed.len(), 3);
        assert_eq!(trimmed[0].end, MIN_SPLIT);
        assert_eq!(axis.length - trimmed[1].end, MIN_SPLIT);
        for contact in [
            vec![0.0..500., 5000.0..15000.],
            vec![0.0..2500., 5000.0..5050., 9000.0..15000.],
        ] {
            let parts = divide(&axis, &contact, &boundary, 420.);
            assert!(parts.iter().any(|p| p.band == Some(WallBand::Unsupported)));
            assert!(!parts.iter().any(|p| p.band == Some(WallBand::Span)));
        }
    }
}
