// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, RegionExpansion.cpp
//! (Bambu Lab, Prusa Research and contributors). Each contour launches
//! a wave only from the parts of its offset inside the receiving island.
mod cuts;

use super::{ClipType, ClipperOffset, EndType, FinePolygons, JoinType, Paths64, SCALE};
use crate::geometry::{Clipper64, FillRule};
use pipeline::Result;

// RegionExpansion.cpp, wave_seeds and merge_splits. A closed contour is
// clipped as an open path. Reunite the two pieces at its artificial cut
// before adding round caps. Never join at a real bank crossing.
fn rejoin_seeds(loops: &Paths64, pieces: &mut Paths64) {
    if pieces.len() < 2 {
        return;
    }
    let mut cuts = std::collections::BTreeMap::new();
    for p in loops.iter().filter_map(|ring| ring.first()) {
        // A shared cut or more than two ends leaves ownership ambiguous.
        cuts.entry([p.x, p.y])
            .and_modify(|pair| *pair = None)
            .or_insert(Some(vec![]));
    }
    for (i, path) in pieces.iter().enumerate() {
        let (Some(a), Some(b)) = (path.first(), path.last()) else {
            continue;
        };
        if a == b {
            continue;
        }
        let (a, b) = ([a.x, a.y], [b.x, b.y]);
        let both = cuts.contains_key(&a) && cuts.contains_key(&b);
        for (p, front) in [(a, true), (b, false)] {
            if let Some(pair) = cuts.get_mut(&p) {
                if both {
                    *pair = None;
                } else if let Some(ends) = pair {
                    ends.push((i, front));
                }
            }
        }
    }
    for ends in cuts.into_values().flatten() {
        let &[(i, first), (j, second)] = ends.as_slice() else {
            continue;
        };
        let mut tail = std::mem::take(&mut pieces[j]);
        let head = &mut pieces[i];
        match (first, second) {
            (true, true) => head.reverse(),
            (true, false) => std::mem::swap(head, &mut tail),
            (false, false) => tail.reverse(),
            (false, true) => {}
        }
        head.extend(tail.into_iter().skip(1));
    }
    pieces.retain(|p| !p.is_empty());
}

fn paths_open(mut loops: Paths64, bank: &FinePolygons, op: ClipType) -> Result<Paths64> {
    for ring in &mut loops {
        if let Some(&first) = ring.first() {
            ring.push(first);
        }
    }
    let mut clip = Clipper64::new();
    clip.add_clip(&bank.0);
    clip.add_open_subject(&loops);
    let mut result = vec![];
    if !clip.execute(op, FillRule::NonZero, &mut vec![], Some(&mut result)) {
        return Err("Bridge boundary clipping failed".into());
    }
    if op == ClipType::Intersection {
        rejoin_seeds(&loops, &mut result);
        cuts::restore(&loops, &bank.0, &mut result);
    }
    Ok(result)
}

fn inflate(mut offset: ClipperOffset, um: f64) -> Result<FinePolygons> {
    let mut output = vec![];
    offset.execute(um * SCALE as f64, &mut output);
    if offset.error_code() != 0 {
        return Err("Bridge wave offset failed".into());
    }
    Ok(FinePolygons(output))
}

impl FinePolygons {
    /// Directions of the unsupported boundary segments. The length of
    /// each vector is the weight in the projection cost.
    pub(crate) fn exposed(self, bank: &Self) -> Result<Vec<[f64; 2]>> {
        let edges = paths_open(self.0, &bank.safety()?, ClipType::Difference)?;
        Ok(edges
            .iter()
            .flat_map(|p| {
                p.array_windows()
                    .map(|[a, b]| [(b.x - a.x) as f64, (b.y - a.y) as f64])
            })
            .collect())
    }

    pub(crate) fn round_grow(&self, distance: f64, tolerance: f64) -> Result<Self> {
        let mut offset = ClipperOffset::new(
            2.,
            tolerance.min(distance * 0.25) * SCALE as f64,
            false,
            false,
        );
        offset.add_paths(&self.0, JoinType::Round, EndType::Polygon);
        inflate(offset, distance)
    }

    pub(crate) fn wave(&self, bank: &Self, reach: f64) -> Result<Option<Self>> {
        if reach <= 0. || self.is_empty() || bank.is_empty() {
            return Ok(None);
        }
        // A seed offset can cross a slit before its first clip. Do
        // not launch a wave into a disconnected island across that slit.
        if self.safety()?.intersection(bank)?.is_empty() {
            return Ok(None);
        }
        // RegionExpansionParameters::build. Use at most five steps
        // and keep each at least four times the seed displacement.
        let mut tiny = (reach * 0.25).min(50.);
        let mut steps = ((reach - tiny) / 100.).ceil().clamp(1., 5.);
        if (reach - tiny) / steps < 4. * tiny {
            steps = ((reach - tiny) / (4. * tiny)).floor().max(1.);
        }
        if steps == 1. {
            tiny = reach * 0.2;
        }
        let step = (reach - tiny) / steps;
        let mut offset = ClipperOffset::new(2., 0., false, false);
        offset.add_paths(&self.0, JoinType::Square, EndType::Polygon);
        let mut seed = inflate(offset, tiny)?;
        cuts::holes(&self.0, &mut seed.0, tiny);
        let paths = paths_open(seed.0, bank, ClipType::Intersection)?;
        if paths.is_empty() {
            return Ok(None);
        }

        let offset = super::offset::WaveOffset::new(step);
        let mut wave = Self(offset.seeds(paths)?).intersection(bank)?;
        for _ in 1..steps as usize {
            wave = Self(offset.step(wave.0)?).intersection(bank)?;
        }
        Ok(Some(wave))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper2_rust::Point64;

    #[test]
    fn opening_a_wave_inside_the_bank_does_not_add_round_caps() {
        let seed = FinePolygons::new(&[vec![[0, 0], [2000, 0], [2000, 2000], [0, 2000]]]);
        let bank =
            |x| FinePolygons::new(&[vec![[x, -2000], [5000, -2000], [5000, 4000], [x, 4000]]]);
        // Tagged RegionExpansion.cpp, one step at 407.07 µm. The artificial
        // seam [208141, -3372] lies inside the bank, on its lower corner.
        let wave = seed.wave(&bank(2000), 407.07).unwrap().unwrap();
        assert_eq!(
            wave.into_working_rings(),
            [vec![
                [200000, -40707],
                [203372, -40707],
                [226399, -31168],
                [231168, -26399],
                [240707, -3372],
                [240707, 203372],
                [231168, 226399],
                [226399, 231168],
                [203372, 240707],
                [200000, 240707],
            ]]
        );
        // A seed offset can cross a real slit. It must not launch a wave there.
        assert!(seed.wave(&bank(2001), 407.07).unwrap().is_none());
    }

    #[test]
    fn only_a_unique_opening_can_reunite_two_fragments() {
        let p = |x| Point64::new(x, 0);
        let source = vec![vec![p(1), p(2), p(0), p(1)]];
        for first in [vec![p(0), p(1)], vec![p(1), p(0)]] {
            for second in [vec![p(2), p(1)], vec![p(1), p(2)]] {
                let mut pieces = vec![first.clone(), second];
                rejoin_seeds(&source, &mut pieces);
                assert_eq!(pieces.len(), 1);
                if pieces[0].first() == Some(&p(2)) {
                    pieces[0].reverse();
                }
                assert_eq!(pieces[0], [p(0), p(1), p(2)]);
            }
        }
        let closed = vec![p(1), p(2), p(3), p(1)];
        for expected in [
            vec![vec![p(0), p(2)], vec![p(2), p(3)]],
            vec![vec![p(0), p(1)], vec![p(1), p(2)], vec![p(1), p(3)]],
            vec![closed, vec![p(1), p(3)]],
        ] {
            let mut pieces = expected.clone();
            rejoin_seeds(&source, &mut pieces);
            assert_eq!(pieces, expected);
        }
    }

    #[test]
    fn side_of_a_chamfer_uses_the_tagged_half_cap() {
        let span = FinePolygons::new(&[vec![
            [0, 0],
            [0, 1600],
            [-400, 2000],
            [-1600, 2000],
            [-2000, 1600],
            [-2000, 0],
        ]]);
        let bank = FinePolygons::new(&[vec![
            [2000, 2000],
            [2000, 5000],
            [-4000, 5000],
            [-4000, 2000],
        ]]);
        // Clipper 6 DoRound emits round(2.1734) intervals on the cap.
        // A third interval would move the right crossing to -3624.
        let wave = span.wave(&bank, 407.07).unwrap().unwrap();
        assert_eq!(
            wave.into_working_rings(),
            [vec![
                [-195986, 200000],
                [-6904, 200000],
                [-5459, 223027],
                [-12361, 229929],
                [-22932, 236991],
                [-25925, 238230],
                [-38381, 240707],
                [-161619, 240707],
                [-174075, 238230],
                [-177068, 236991],
                [-187639, 229929],
                [-194541, 223027]
            ]]
        );
    }

    #[test]
    fn successive_fronts_wrap_an_opening_without_filling_it() {
        let span = FinePolygons::new(&[vec![
            [-1000, -1000],
            [1000, -1000],
            [1000, 1000],
            [-1000, 1000],
        ]]);
        let bank = FinePolygons::new(&[
            vec![[-4000, -4000], [4000, -4000], [4000, 4000], [-4000, 4000]],
            vec![[-1000, -1000], [-1000, 1000], [1000, 1000], [1000, -1000]],
            vec![[1230, -100], [1230, 100], [1600, 100], [1600, -100]],
        ]);
        // Tagged wavefront_step after four clips, on the 10 nm grid.
        let rings = span
            .wave(&bank, 1000.)
            .unwrap()
            .unwrap()
            .into_working_rings();
        assert_eq!(rings.len(), 3);
        assert!(rings[0].contains(&[195858, 0]));
        assert_eq!(
            rings[1],
            [
                [-100000, -100000],
                [-100000, 100000],
                [100000, 100000],
                [100000, -100000]
            ]
        );
        assert_eq!(
            rings[2],
            [
                [123000, -10000],
                [123000, 10000],
                [160000, 10000],
                [160000, -10000]
            ]
        );
    }

    #[test]
    fn proper_open_cuts_follow_the_tagged_sweep() {
        let seed = [
            [0, 0],
            [1600, 0],
            [2000, 400],
            [2000, 1600],
            [1600, 2000],
            [0, 2000],
        ];
        let bank = [[2000, -2000], [5000, -2000], [5000, 4000], [2000, 4000]];
        // An open cut of the same chamfer in three orientations.
        // On this edge the fused result is just below 28486, while
        // horizontal intersections go through TopX and round to nearest.
        for (rotation, start) in [
            (0, [200000, 28485]),
            (1, [-28486, 200000]),
            (2, [-200000, -28485]),
        ] {
            let turn = |ring: &[[i64; 2]]| {
                FinePolygons::new(&[ring
                    .iter()
                    .map(|&[x, y]| match rotation {
                        0 => [x, y],
                        1 => [-y, x],
                        _ => [-x, -y],
                    })
                    .collect()])
            };
            let mut offset = ClipperOffset::new(2., 0., false, false);
            offset.add_paths(&turn(&seed).0, JoinType::Square, EndType::Polygon);
            let expanded = inflate(offset, 407.07 * 0.2).unwrap();
            let pieces = paths_open(expanded.0, &turn(&bank), ClipType::Intersection).unwrap();
            assert_eq!(pieces.len(), 1);
            let p = pieces[0][0];
            assert_eq!([p.x, p.y], start);
        }
    }

    #[test]
    fn opening_a_shrunken_hole_keeps_the_legacy_cleanup_intersections() {
        let span = FinePolygons::new(&[
            vec![[-4000, -4000], [4000, -4000], [4000, 4000], [-4000, 4000]],
            vec![
                [-900, 500],
                [0, 900],
                [1000, 500],
                [1000, -500],
                [500, -1000],
                [-500, -1000],
                [-1000, -500],
            ],
        ]);
        let mut offset = ClipperOffset::new(2., 0., false, false);
        offset.add_paths(&span.0, JoinType::Square, EndType::Polygon);
        let mut seed = inflate(offset, 20.).unwrap();
        let mut modified = seed.0.clone();
        let hole = modified
            .iter_mut()
            .find(|r| !clipper2_rust::is_positive(r))
            .unwrap();
        hole.pop();
        let original = modified.clone();
        cuts::holes(&span.0, &mut modified, 20.);
        assert_eq!(modified, original);
        // Tagged Clipper2, 20 µm inward square. The leftmost cleanup
        // crossing at (-97915.727, -49256.273) is truncated.
        cuts::holes(&span.0, &mut seed.0, 20.);
        let rings = seed.into_working_rings();
        assert_eq!(rings.len(), 2);
        assert_eq!(
            rings[1],
            [
                [-97915, -49256],
                [-88125, 48644],
                [41, 87829],
                [98000, 48645],
                [98000, -49172],
                [49172, -98000],
                [-49172, -98000]
            ]
        );
    }
}
