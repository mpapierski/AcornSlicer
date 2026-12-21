// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, FillRectilinear.cpp,
//! generate_montonous_regions, connect_monotonic_regions and
//! chain_monotonic_regions (Bambu Lab, Prusa Research and contributors).
//! Work on immutable, clipped row indices. A link is a precedence constraint,
//! never a request to deposit a connecting line.
use crate::Point;

fn squared(a: Point, b: Point) -> i128 {
    i128::from(a[0] - b[0]).pow(2) + i128::from(a[1] - b[1]).pow(2)
}

#[derive(Default)]
struct Region {
    rows: Vec<usize>,
    waiting: usize,
    unlock: Vec<usize>,
}

#[derive(Clone, Copy)]
pub(crate) enum Opening {
    Nearest,
    Studio,
}

pub(crate) fn schedule_rows(
    rows: &[crate::Segment],
    width_um: i64,
    at: Point,
    opening: Opening,
) -> Vec<(usize, bool)> {
    schedule(rows, width_um, at, opening, |_, _, _, _| None)
}

pub(crate) fn schedule(
    rows: &[crate::Segment],
    width_um: i64,
    mut at: Point,
    opening: Opening,
    turn: impl Fn(usize, bool, usize, bool) -> Option<f32>,
) -> Vec<(usize, bool)> {
    if rows.is_empty() {
        return vec![];
    }
    let along = usize::from(rows[0][0][0] == rows[0][1][0]);
    let across = 1 - along;
    let key = |i: usize| {
        let [a, b] = rows[i];
        let scan = if along == 1 { -a[across] } else { a[across] };
        (scan, a[along].min(b[along]), a[along].max(b[along]))
    };
    let mut ids: Vec<_> = (0..rows.len()).collect();
    ids.sort_unstable_by_key(|&i| (key(i), i));
    // A row that splits at a hole constrains both successors. Stop a run at
    // either a split or a merge. Overlap is tested only on adjacent rows.
    let mut previous: &[usize] = &[];
    let mut parents = vec![vec![]; rows.len()];
    let mut children = vec![0; rows.len()];
    for group in ids.chunk_by(|&a, &b| key(a).0 == key(b).0) {
        if !previous.is_empty() && key(group[0]).0 - key(previous[0]).0 <= width_um + 1 {
            let mut start = 0;
            for &i in group {
                let (_, lo, hi) = key(i);
                while start < previous.len() && key(previous[start]).2 <= lo {
                    start += 1;
                }
                for &j in &previous[start..] {
                    if key(j).1 >= hi {
                        break;
                    }
                    parents[i].push(j);
                    children[j] += 1;
                }
            }
        }
        previous = group;
    }
    let mut owner = vec![0; rows.len()];
    let mut regions = Vec::<Region>::new();
    for i in ids {
        let region = match parents[i].as_slice() {
            &[p] if children[p] == 1 => owner[p],
            predecessors => {
                let id = regions.len();
                for &p in predecessors {
                    regions[owner[p]].unlock.push(id);
                }
                regions.push(Region {
                    waiting: predecessors.len(),
                    ..Default::default()
                });
                id
            }
        };
        owner[i] = region;
        regions[region].rows.push(i);
    }

    // FillRectilinear::montonous_region_path_length. A single region
    // has just two possible routes. Studio compares their internal
    // links without charging for the approach from earlier paths.
    // The top raster has no extruding links. On a tie the first visit
    // of Studio's default mt19937_64 search starts high in scan space
    // (the lower coordinate in our two object-space scan directions).
    if matches!(opening, Opening::Studio)
        && let [region] = &regions[..]
    {
        let start = |i: usize, flip: bool| {
            let [a, b] = rows[region.rows[i]];
            (a[along] > b[along]) ^ !i.is_multiple_of(2) ^ flip
        };
        let links = |flip| {
            region
                .rows
                .array_windows()
                .enumerate()
                .fold(0f32, |total, (i, &[a, b])| {
                    let from = rows[a][usize::from(!start(i, flip))];
                    let to = rows[b][usize::from(start(i + 1, flip))];
                    let cost = turn(a, start(i, flip), b, start(i + 1, flip))
                        .map_or_else(|| (squared(from, to) as f32).sqrt(), |length| 0.5 * length);
                    total + cost
                })
        };
        let flip = links(true) < links(false);
        return region
            .rows
            .iter()
            .enumerate()
            .map(|(i, &index)| (index, start(i, flip)))
            .collect();
    }

    // Studio searches over the directed region graph. Choose a deterministic
    // nearest ready entry here. Only the initial direction of a run is free.
    let mut ready: Vec<_> = regions
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (r.waiting == 0).then_some(i))
        .collect();
    let mut order = Vec::with_capacity(rows.len());
    while !ready.is_empty() {
        let (_, id, mut reverse, slot) = ready
            .iter()
            .take(256)
            .enumerate()
            .map(|(slot, &id)| {
                let [a, b] = rows[regions[id].rows[0]];
                let (f, r) = (squared(at, a), squared(at, b));
                (f.min(r), id, r < f, slot)
            })
            .min()
            .unwrap();
        ready.swap_remove(slot);
        for &index in &regions[id].rows {
            order.push((index, reverse));
            at = rows[index][usize::from(!reverse)];
            reverse = !reverse;
        }
        for next in std::mem::take(&mut regions[id].unlock) {
            regions[next].waiting -= 1;
            if regions[next].waiting == 0 {
                ready.push(next);
            }
        }
    }
    debug_assert_eq!(order.len(), rows.len());
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InfillPaths;
    #[test]
    fn a_valid_contour_turn_costs_half_its_length_in_a_connected_region() {
        let rows = [[[0, 0], [4000, 0]], [[0, 400], [4000, 400]]];
        let order = schedule(&rows, 440, [0, 0], Opening::Studio, |a, back, b, next| {
            assert_eq!((a, b), (0, 1));
            assert_ne!(back, next);
            back.then_some(700.)
        });
        // The contour return on the left costs 350 µm. A transfer on
        // the right costs the full 400 µm between the free ends.
        assert_eq!(order, [(0, true), (1, false)]);
    }

    #[test]
    fn studio_prices_both_directions_of_a_taper_without_the_approach() {
        let rows = [[[0, 0], [6000, 0]], [[0, 380], [3000, 380]]];
        for at in [[0, 0], [6000, 0]] {
            let route = schedule_rows(&rows, 420, at, Opening::Studio);
            assert_eq!(route, [(0, true), (1, false)]);
        }
        let route = schedule_rows(&rows, 420, [0, 0], Opening::Nearest);
        assert_eq!(route, [(0, false), (1, true)]);
    }

    #[test]
    fn studio_tie_starts_at_scan_high_and_respects_the_stored_direction() {
        let rows = [[[0, 0], [0, 6000]], [[380, 6000], [380, 0]]];
        let route = schedule_rows(&rows, 420, [380, 6000], Opening::Studio);
        assert_eq!(route, [(1, true), (0, true)]);
    }

    #[test]
    fn both_arms_of_a_hole_are_printed_after_the_split_and_before_the_merge() {
        let lines = InfillPaths {
            runs: Vec::new(),
            width_um: 420,
            segments: vec![
                [[0, 0], [9000, 0]],
                [[0, 380], [2000, 380]],
                [[6000, 380], [9000, 380]],
                [[0, 760], [2000, 760]],
                [[6000, 760], [9000, 760]],
                [[0, 1140], [9000, 1140]],
            ],
        };
        for entry in [[0, 0], [9000, 1140]] {
            let order = schedule_rows(&lines.segments, lines.width_um, entry, Opening::Nearest);
            assert_eq!(
                order,
                schedule_rows(&lines.segments, lines.width_um, entry, Opening::Nearest)
            );
            let ids: Vec<_> = order.iter().map(|p| p.0).collect();
            assert!(ids == [0, 1, 3, 2, 4, 5] || ids == [0, 2, 4, 1, 3, 5]);
        }
    }
}
