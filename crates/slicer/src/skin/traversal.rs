// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, FillRectilinear.cpp,
//! generate_montonous_regions, connect_monotonic_regions and
//! chain_monotonic_regions (Bambu Lab, Prusa Research and contributors).
//! Work on immutable, clipped row indices. A link is a precedence constraint,
//! never a request to deposit a connecting line.
mod ant;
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
pub(crate) enum Opening<'a> {
    Nearest,
    /// The two innermost bounds of each stroke, in the same direction.
    Studio(&'a [crate::Segment]),
    /// A top raster already knows which adjacent strokes share inner boundaries.
    Contours(&'a [crate::Segment], &'a [[usize; 2]]),
}

pub(crate) fn schedule_rows(
    rows: &[crate::Segment],
    width_um: i64,
    at: Point,
    opening: Opening<'_>,
) -> Vec<(usize, bool)> {
    schedule(rows, width_um, at, opening, |_, _, _, _| None)
}

pub(crate) fn schedule(
    rows: &[crate::Segment],
    width_um: i64,
    mut at: Point,
    opening: Opening<'_>,
    turn: impl Fn(usize, bool, usize, bool) -> Option<f32>,
) -> Vec<(usize, bool)> {
    if rows.is_empty() {
        return vec![];
    }
    let along = usize::from(rows[0][0][0] == rows[0][1][0]);
    let across = 1 - along;
    // Tips touching an outer contour can overlap in projection across
    // a hole. Studio constructs the precedence graph on inner crossings.
    let spans = match opening {
        Opening::Studio(crossings) | Opening::Contours(crossings, _) => crossings,
        Opening::Nearest => rows,
    };
    debug_assert_eq!(spans.len(), rows.len());
    let key = |i: usize| {
        let [a, b] = spans[i];
        let scan = if along == 1 { -a[across] } else { a[across] };
        (scan, a[along].min(b[along]), a[along].max(b[along]))
    };
    let mut ids: Vec<_> = (0..rows.len()).collect();
    ids.sort_unstable_by_key(|&i| (key(i), i));
    // A row that splits at a hole constrains both successors. Stop a run at
    // either a split or a merge. Use adjacent row overlap when the clip
    // does not supply a contour graph.
    let mut parents = vec![vec![]; rows.len()];
    let mut children = vec![0; rows.len()];
    if let Opening::Contours(_, links) = opening {
        for &[a, b] in links {
            parents[b].push(a);
            children[a] += 1;
        }
    } else {
        let mut previous: &[usize] = &[];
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

    // Bound the quadratic link matrix to 3 MiB per pass. Highly
    // fragmented scans retain the linear-space scheduler below.
    if let Opening::Studio(crossings) | Opening::Contours(crossings, _) = opening
        && regions.len() <= 256
    {
        return ant::schedule(&regions, rows, crossings, along, &turn);
    }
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
        let order = schedule(
            &rows,
            440,
            [0, 0],
            Opening::Studio(&rows),
            |a, back, b, next| {
                assert_eq!((a, b), (0, 1));
                assert_ne!(back, next);
                back.then_some(700.)
            },
        );
        // The contour return on the left costs 350 µm. A transfer on
        // the right costs the full 400 µm between the free ends.
        assert_eq!(order, [(0, true), (1, false)]);
    }

    #[test]
    fn studio_prices_both_directions_of_a_taper_without_the_approach() {
        let rows = [[[0, 0], [6000, 0]], [[0, 380], [3000, 380]]];
        for at in [[0, 0], [6000, 0]] {
            let route = schedule_rows(&rows, 420, at, Opening::Studio(&rows));
            assert_eq!(route, [(0, true), (1, false)]);
        }
        let route = schedule_rows(&rows, 420, [0, 0], Opening::Nearest);
        assert_eq!(route, [(0, false), (1, true)]);
    }

    #[test]
    fn studio_tie_starts_at_scan_high_and_respects_the_stored_direction() {
        let rows = [[[0, 0], [0, 6000]], [[380, 6000], [380, 0]]];
        let route = schedule_rows(&rows, 420, [380, 6000], Opening::Studio(&rows));
        assert_eq!(route, [(1, true), (0, true)]);
    }

    #[test]
    fn studio_uses_inner_crossings_to_keep_the_two_sides_of_a_stepped_hole_independent() {
        // The left tip at 6150 overlaps the next right stroke at 6000.
        // Their inner crossings leave a gap so either arm may go first.
        let horizontal = [
            [[0, 0], [12000, 0]],
            [[0, 380], [6150, 380]],
            [[7000, 380], [12000, 380]],
            [[0, 760], [5300, 760]],
            [[6000, 760], [12000, 760]],
            [[0, 1140], [5300, 1140]],
            [[6000, 1140], [12000, 1140]],
            [[0, 1520], [12000, 1520]],
        ];
        let inner = horizontal.map(|[[x, y], [a, b]]| [[x + 190, y], [a - 190, b]]);
        let rotate = |row: crate::Segment| row.map(|[x, y]| [-y, x]);
        for (rows, core) in [
            (horizontal, inner),
            (horizontal.map(rotate), inner.map(rotate)),
        ] {
            // Studio chain_monotonic_regions for this four-region graph.
            let expected = [
                (0, false),
                (2, true),
                (4, false),
                (6, true),
                (1, true),
                (3, false),
                (5, true),
                (7, false),
            ];
            for origin in [[0, 0], [12000, 1520]] {
                assert_eq!(
                    schedule_rows(&rows, 420, origin, Opening::Studio(&core)),
                    expected
                );
            }
            assert_ne!(
                schedule_rows(&rows, 420, [0, 0], Opening::Studio(&rows)),
                expected
            );
        }
    }

    #[test]
    fn bounded_search_preserves_all_disconnected_rows() {
        let rows: Vec<_> = (0..300)
            .map(|i| [[0, 1000 * i], [1000, 1000 * i]])
            .collect();
        let ordered = schedule_rows(&rows, 420, [0, 0], Opening::Studio(&rows));
        let mut ids: Vec<_> = ordered.iter().map(|p| p.0).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..rows.len()).collect::<Vec<_>>());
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
