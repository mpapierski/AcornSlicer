// SPDX-License-Identifier: AGPL-3.0-only
//! Preserve the generated paths as a fallback. Only a complete, isolated
//! pass can be replaced. No links between passes, islands or closed loops.
use super::{SolidPath, SolidPaths};
use crate::{
    Regions, Ring, WallPaths,
    bead::Line,
    connect::solid_turns,
    geometry::{self, Insets},
    stages::Normalize,
};
use pipeline::{Artifact, LayerPort, Result, Stage};
use std::ops::Range;

#[derive(Hash, PartialEq, Eq)]
pub(super) enum Strategy {
    Strip,
    Raster,
}

#[derive(Hash)]
struct Pass {
    range: Range<usize>,
    area: Regions,
    strategy: Strategy,
}

#[derive(Default, Hash)]
pub struct SolidDraft {
    pub raw: SolidPaths,
    passes: Vec<Pass>,
}

impl SolidDraft {
    pub(super) fn record(&mut self, start: usize, area: Regions, strategy: Strategy) {
        let paths = &self.raw.paths[start..];
        if paths.len() > 1
            && paths.iter().all(|p| {
                p.pass == start
                    && p.points.len() == 2
                    && !p.from_loop
                    && p.width_um == paths[0].width_um
                    && p.vertical == paths[0].vertical
            })
        {
            self.passes.push(Pass {
                range: start..self.raw.paths.len(),
                area,
                strategy,
            });
        }
    }

    pub(super) fn bytes(&self) -> usize {
        self.raw.bytes()
            + self.passes.capacity() * size_of::<Pass>()
            + self
                .passes
                .iter()
                .map(|p| Normalize::bytes(&p.area))
                .sum::<usize>()
    }
}

pub(super) fn build(
    draft: &LayerPort<SolidDraft>,
    interior: &LayerPort<Regions>,
    walls: &LayerPort<WallPaths>,
    first: Line,
    normal: Line,
) -> LayerPort<SolidPaths> {
    draft
        .zip(&interior.zip(walls))
        .derive("Solid passes", |(draft, bounds)| {
            (
                draft.clone(),
                draft
                    .passes
                    .iter()
                    .any(|p| p.strategy == Strategy::Strip)
                    .then(|| bounds.0.clone()),
                (!draft.passes.is_empty()).then(|| bounds.1.clone()),
            )
        })
        .map_first(Connect(first), Connect(normal))
}

#[derive(Hash)]
struct Connect(Line);

impl Stage for Connect {
    type Input = (
        Artifact<SolidDraft>,
        Option<Artifact<Regions>>,
        Option<Artifact<WallPaths>>,
    );
    type Output = SolidPaths;
    const NAME: &'static str = "Solid continuity";
    fn settings(&self) -> String {
        format!(
            "{} · single-bead strips · contour turns ≤ 3 pitches",
            self.0
        )
    }
    fn run(&self, (draft, interior, walls): &Self::Input) -> Result<SolidPaths> {
        let Some(walls) = walls else {
            return Ok(draft.raw.clone());
        };
        let raw = &draft.raw.paths;
        let mut paths = Vec::with_capacity(raw.len());
        let mut start = 0;
        for pass in &draft.passes {
            paths.extend_from_slice(&raw[start..pass.range.start]);
            let source = &raw[pass.range.clone()];
            let first = &source[0];
            let line = Line {
                width_um: first.width_um,
                pitch_um: first.width_um - (self.0.width_um - self.0.pitch_um),
            };
            let replacement = match pass.strategy {
                Strategy::Raster => {
                    let rows: Vec<_> = source.iter().map(|p| [p.points[0], p.points[1]]).collect();
                    solid_turns(line, &rows, &pass.area, walls)?
                }
                Strategy::Strip => {
                    let interior = interior.as_ref().ok_or("Missing strip boundary")?;
                    strip(&pass.area, interior, walls, line)?.map(|path| vec![path])
                }
            };
            if let Some(chains) = replacement {
                paths.extend(chains.into_iter().map(|points| SolidPath {
                    floating: vec![false; points.len() - 1],
                    points,
                    pass: first.pass,
                    width_um: first.width_um,
                    vertical: first.vertical,
                    from_loop: false,
                }));
            } else {
                paths.extend_from_slice(source);
            }
            start = pass.range.end;
        }
        paths.extend_from_slice(&raw[start..]);
        Ok(SolidPaths {
            paths,
            transverse_islands: draft.raw.transverse_islands,
        })
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

fn area2(rings: &Regions) -> i128 {
    rings.iter().map(|r| geometry::twice_area(r)).sum()
}

// Follow the post-wall boundary, including the inside of a hole. Offsetting
// the strip itself by half its spacing would erase it. A constant-width
// centreline is appropriate only where one bead accounts for the strip.
fn strip(
    area: &Regions,
    interior: &Regions,
    walls: &WallPaths,
    line: Line,
) -> Result<Option<Ring>> {
    let Line {
        width_um: width,
        pitch_um: pitch,
    } = line;
    if area.len() != 1 || pitch < 2 {
        return Ok(None);
    }
    let mut candidate = None;
    for ring in Insets::new(interior).at((pitch + 1) / 2)? {
        for path in geometry::clip_contour(&ring, area)? {
            if candidate.is_some() || path.first() == path.last() {
                return Ok(None);
            }
            candidate = Some(path);
        }
    }
    let Some(mut path) = candidate else {
        return Ok(None);
    };
    // Reserve space for the round caps at the two free ends. Insetting the
    // whole strip to shorten the ends would split curved, tapering bands.
    for _ in 0..2 {
        super::trim_end(&mut path, pitch as f64 / 3.);
        path.reverse();
    }
    let tolerance = (pitch / 40).max(1);
    let path = geometry::simplify_open(&path, tolerance as f64);
    if path.len() < 2 || !geometry::covers_path(area, &path)? {
        return Ok(None);
    }
    for (i, &edge) in path.array_windows().enumerate() {
        if edge[0] == edge[1]
            || path[..i]
                .array_windows()
                .any(|&prior| geometry::closer_than(prior, edge, 1))
            || walls.loops.iter().any(|wall| {
                let gap = ((wall.width_um + width) / 2 - (width - pitch) - pitch / 16 - 2)
                    .max((wall.width_um.max(width) + 1) / 2);
                geometry::edges(&wall.points).any(|s| geometry::closer_than(edge, s, gap))
            })
        {
            return Ok(None);
        }
    }
    let footprint = geometry::stroke_area(&path, pitch)?;
    let target = area2(area);
    // Most of the nominal footprint must coincide with the strip. Reject
    // missing material that could fit an independent narrow track and limit
    // any protrusion into the neighbouring fill to a third of a pitch.
    for (delta, radius) in [
        (geometry::difference(area, &footprint)?, pitch * 3 / 8),
        (geometry::difference(&footprint, area)?, (pitch + 5) / 6),
    ] {
        if area2(&delta) * 12 > target || !Insets::new(&delta).at(radius)?.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Wall, geometry::Pattern};

    const LINE: Line = Line {
        width_um: 440,
        pitch_um: 400,
    };

    fn rect(x: i64, y: i64, right: i64, top: i64) -> Ring {
        vec![[x, y], [right, y], [right, top], [x, top]]
    }

    #[test]
    fn a_single_bead_follows_both_returns_and_respects_printed_walls() {
        let interior = vec![rect(0, 0, 20_000, 20_000)];
        let strip_area = vec![vec![
            [0, 0],
            [20_000, 0],
            [20_000, 10_000],
            [19_600, 10_000],
            [19_600, 400],
            [400, 400],
            [400, 10_000],
            [0, 10_000],
        ]];
        let mut walls = WallPaths {
            loops: vec![Wall {
                points: rect(-200, -200, 20_200, 20_200),
                depth: 0,
                width_um: 440,
            }],
        };
        let fit = |walls: &WallPaths| strip(&strip_area, &interior, walls, LINE).unwrap();
        let path = fit(&walls).unwrap();
        assert_eq!(path, [[200, 9867], [200, 200], [19800, 200], [19800, 9867]]);
        assert_eq!(fit(&walls), Some(path));
        walls.loops[0].points = rect(-200, -30, 20_200, 20_200);
        assert!(fit(&walls).is_none());
        // A branch into the middle of the object needs its own material.
        let mut branched = strip_area;
        branched.push(rect(9_800, 0, 10_200, 9_000));
        let branched = geometry::normalize(&branched).unwrap();
        assert!(
            strip(&branched, &interior, &WallPaths { loops: vec![] }, LINE)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn turns_keep_each_row_once_on_both_axes_and_stay_out_of_holes_and_other_islands() {
        let mut hole = rect(3000, 3000, 7000, 7000);
        hole.reverse();
        let area = vec![
            rect(0, 0, 10_000, 10_000),
            hole,
            rect(11_000, 0, 15_000, 10_000),
        ];
        let walls = WallPaths { loops: vec![] };
        for vertical in [false, true] {
            let rows = geometry::lines(&area, vertical, LINE, Pattern::Solid).unwrap();
            let connected = solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap();
            assert!(connected.len() < rows.len() / 2);
            assert_eq!(
                solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap(),
                connected
            );
            let axis = usize::from(vertical);
            let mut observed = vec![0; rows.len()];
            for path in connected {
                assert!(geometry::covers_path(&area, &path).unwrap());
                assert!(path.iter().all(|p| p[0] <= 10_000) || path.iter().all(|p| p[0] >= 11_000));
                for &[a, b] in path.array_windows() {
                    assert_ne!(a, b);
                    if a[axis] == b[axis] {
                        assert!((a[1 - axis] - b[1 - axis]).abs() <= LINE.pitch_um);
                    } else {
                        let index = rows
                            .iter()
                            .position(|&[lo, hi]| {
                                a[1 - axis] == lo[1 - axis]
                                    && b[1 - axis] == lo[1 - axis]
                                    && a.min(b) >= lo
                                    && a.max(b) <= hi
                            })
                            .unwrap();
                        observed[index] += 1;
                    }
                }
            }
            assert!(observed.iter().all(|&count| count == 1));
        }
    }

    #[test]
    fn dense_turns_reject_a_wall_that_moves_into_the_inset() {
        let area = vec![rect(0, 0, 5000, 3000)];
        let rows = [500, 900, 1300].map(|y| [[-60, y], [5060, y]]);
        let mut walls = WallPaths {
            loops: vec![Wall {
                points: rect(-200, -200, 5200, 3200),
                depth: 0,
                width_um: LINE.width_um,
            }],
        };
        let paths = solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].first(), Some(&rows[0][1]));
        assert_eq!(paths[0].last(), Some(&rows[2][0]));
        walls.loops[0].points = rect(-30, -200, 5030, 3200);
        assert!(solid_turns(LINE, &rows, &area, &walls).unwrap().is_none());
    }

    #[test]
    fn grazing_rows_keep_their_full_anchors_and_missing_rows_are_never_skipped() {
        let area = vec![rect(0, 0, 5000, 3000)];
        let walls = WallPaths { loops: vec![] };
        let rows = [100, 500, 900, 1700, 2100].map(|y| [[0, y], [5000, y]]);
        let paths = solid_turns(LINE, &rows, &area, &walls).unwrap().unwrap();
        assert_eq!(paths.len(), 3);
        assert!(paths.iter().any(|p| *p == rows[0]));
        assert!(
            paths
                .iter()
                .all(|p| p.iter().all(|x| x[1] <= 900) || p.iter().all(|x| x[1] >= 1700))
        );
        assert!(
            solid_turns(LINE, &[rows[2], rows[3]], &area, &walls)
                .unwrap()
                .is_none()
        );
    }
}
