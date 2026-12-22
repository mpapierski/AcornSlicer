// SPDX-License-Identifier: AGPL-3.0-only
//! Port of Bambu Studio v02.09.02.62, FillRectilinear.cpp,
//! plan_monotonic_route (Bambu Lab, Prusa Research and contributors).
//! Schedule immutable tracks. Short links are a routing preference only.
//! Transfer generation still decides which moves require a retraction.
use super::{Fill, LocalOrder, LocalPath, squared};
use crate::{
    GapPaths, InfillPaths, Point, Segment, TopRowVisit,
    skin::traversal::{Opening, schedule_rows},
};

struct Row {
    index: usize,
    reverse: bool,
    ends: Segment,
    island: usize,
}

#[derive(Clone, Copy)]
struct End {
    // Insertion slots just before and after the complete top line.
    slots: [usize; 2],
    side: usize,
    p: Point,
}

// Scan outward from the nearest column in each direction. Once the
// column alone costs more than the best link, discard that entire side.
fn nearest(probes: &[Point], sorted: &[End], axis: usize) -> (End, i128) {
    let mut best = (sorted[0], i128::MAX);
    for &p in probes {
        let i = sorted.partition_point(|e| e.p[axis] < p[axis]);
        let mut visit = |e: &End| {
            if (i128::from(e.p[axis]) - i128::from(p[axis])).pow(2) > best.1 {
                return false;
            }
            let d = squared(p, e.p);
            if d < best.1 {
                best = (*e, d);
            }
            true
        };
        sorted[i..].iter().all(&mut visit);
        sorted[..i].iter().rev().all(visit);
    }
    best
}

#[derive(Clone, Copy)]
enum Item {
    Row(usize),
    Gap(usize, Option<usize>),
}

pub(super) fn append(
    order: &mut LocalOrder,
    at: Point,
    top: &InfillPaths,
    islands: &[usize],
    gaps: &GapPaths,
) {
    visit(at, top, islands, gaps, None, |_, path| order.push(path));
}

/// Supply the owning monotonic pass along with the stroke, including
/// residuals attached before its first row or after its last row.
pub(super) fn visit(
    mut at: Point,
    top: &InfillPaths,
    islands: &[usize],
    gaps: &GapPaths,
    sweep: Option<&[TopRowVisit]>,
    mut emit: impl FnMut(Option<usize>, LocalPath),
) {
    // Studio chains each no_sort top pass as an independent entity.
    // Neighbours in the source array need not be neighbours in the
    // eventual route. The default route keeps all passes consecutive.
    let independent = sweep.is_some();
    let mut start = 0;
    let mut rows = Vec::with_capacity(top.segments.len());
    for (island, &end) in islands.iter().enumerate() {
        // Only Studio uses the geometry pass verbatim. Other policies
        // choose a traversal from the current approach point.
        let nearest;
        let pass = if let Some(sweep) = sweep {
            &sweep[start..end]
        } else {
            nearest = schedule_rows(
                &top.segments[start..end],
                top.width_um,
                at,
                Opening::Nearest,
            )
            .into_iter()
            .map(|(i, reverse)| TopRowVisit {
                index: start + i,
                reverse,
            })
            .collect::<Vec<_>>();
            &nearest
        };
        for &TopRowVisit { index, reverse } in pass {
            let mut ends = top.segments[index];
            if reverse {
                ends.swap(0, 1);
            }
            at = ends[1];
            rows.push(Row {
                index,
                reverse,
                ends,
                island,
            });
        }
        start = end;
    }
    debug_assert_eq!(start, top.segments.len());
    let first = gaps.paths.len() - gaps.top_count;
    let limit = i128::from(3 * top.width_um).pow(2);
    let mut items = Vec::with_capacity(rows.len() + gaps.top_count);
    if gaps.top_count == 0 {
        items.extend((0..rows.len()).map(Item::Row));
    } else if rows.is_empty() {
        // Entire exposed area reduced to variable-width tracks.
        let mut left: Vec<_> = (first..gaps.paths.len()).collect();
        while !left.is_empty() {
            let (_, slot, exit) = left
                .iter()
                .enumerate()
                .map(|(slot, &index)| {
                    let p = &gaps.paths[index].points;
                    let [a, b] = [p[0], *p.last().unwrap()];
                    let (d, e) = (squared(at, a), squared(at, b));
                    (d.min(e), slot, if d <= e { b } else { a })
                })
                .min()
                .unwrap();
            let index = left.remove(slot);
            items.push(Item::Gap(index, None));
            at = exit;
        }
    } else {
        let axis = usize::from(rows[0].ends[0][1] == rows[0].ends[1][1]);
        let mut spans = vec![[i64::MAX, i64::MIN]; islands.len()];
        let mut endpoints = Vec::with_capacity(2 * rows.len());
        // FillRectilinear.cpp::polylines_from_paths rejoins consecutive
        // pieces of a pinched row before looking for gap endpoints. Keep
        // both physical stroke IDs, exposing only the two outside tips.
        let mut start_of_line = 0;
        for group in
            rows.chunk_by(|a, b| independent && a.island == b.island && a.ends[1] == b.ends[0])
        {
            let span = &mut spans[group[0].island];
            let tips = [group[0].ends[0], group.last().unwrap().ends[1]];
            let slots = [start_of_line, start_of_line + group.len()];
            for (side, p) in tips.into_iter().enumerate() {
                span[0] = span[0].min(p[axis]);
                span[1] = span[1].max(p[axis]);
                endpoints.push(End { slots, side, p });
            }
            start_of_line = slots[1];
        }
        endpoints.sort_by_key(|e| e.p[axis]);
        let linked = |i: usize| {
            i > 0
                && i < rows.len()
                && (!independent || rows[i - 1].island == rows[i].island)
                && squared(rows[i - 1].ends[1], rows[i].ends[0]) <= limit
        };
        let mut insert = vec![vec![]; rows.len() + 1];
        for (index, gap) in gaps.paths.iter().enumerate().skip(first) {
            let p = &gap.points;
            let ends = [p[0], *p.last().unwrap()];
            let probes = if ends[0] == ends[1] {
                &p[..p.len() - 1]
            } else {
                &ends[..]
            };
            let (endpoint, mut distance) = nearest(probes, &endpoints, axis);
            let low = probes.iter().map(|p| p[axis]).min().unwrap();
            let high = probes.iter().map(|p| p[axis]).max().unwrap();
            let slots = endpoint.slots;
            let island = rows[slots[0]].island;
            let [a, b] = spans[island];
            let right = low.midpoint(high) > endpoint.p[axis];
            let boundary = if right { b <= high } else { a >= low };
            let mut side = endpoint.side;
            // Keep a short row-to-row transition intact if the residual
            // lies outside this island and the other insertion is free.
            if boundary && linked(slots[side]) && !linked(slots[1 - side]) {
                side = 1 - side;
                let tip = rows[slots[side] - side].ends[side];
                distance = probes.iter().map(|&p| squared(p, tip)).min().unwrap();
            }
            // Leaving a row, visit near tracks first. Approaching the next
            // row, reverse that sort so the last track is the nearest.
            insert[slots[side]].push((
                side == 0,
                if side == 0 { -distance } else { distance },
                index,
                island,
            ));
        }
        for (i, mut placed) in insert.into_iter().enumerate() {
            placed.sort_unstable();
            items.extend(
                placed
                    .into_iter()
                    .map(|(_, _, index, island)| Item::Gap(index, Some(island))),
            );
            if i < rows.len() {
                items.push(Item::Row(i));
            }
        }
    }

    let owner = |item: &Item| match *item {
        Item::Gap(_, island) => island,
        Item::Row(i) => Some(rows[i].island),
    };
    let mut previous = None;
    for (pos, &item) in items.iter().enumerate() {
        let (fill, index, reverse, exit, island) = match item {
            Item::Row(i) => {
                let r = &rows[i];
                (Fill::Top, r.index, r.reverse, r.ends[1], Some(r.island))
            }
            Item::Gap(index, island) => {
                let p = &gaps.paths[index].points;
                let n = p.len() - 1;
                let adjacent = |item: &Item| !independent || owner(item) == island;
                let previous = previous.filter(|_| pos > 0 && adjacent(&items[pos - 1]));
                let next =
                    items
                        .get(pos + 1)
                        .filter(|item| adjacent(item))
                        .map(|&next| match next {
                            Item::Row(i) => rows[i].ends[0],
                            Item::Gap(j, _) => {
                                let q = &gaps.paths[j].points;
                                let ends = [q[0], *q.last().unwrap()];
                                *ends
                                    .iter()
                                    .min_by_key(|&&a| squared(a, p[0]).min(squared(a, p[n])))
                                    .unwrap()
                            }
                        });
                let score = |a, after, before, b| {
                    let (u, x) = link(previous, a, after, limit);
                    let (v, y) = link(next, b, before, limit);
                    (u + v, x + y)
                };
                let reverse = !gaps.paths[index].from_loop
                    && p[0] != p[n]
                    && score(p[n], p[n - 1], p[1], p[0]) < score(p[0], p[1], p[n - 1], p[n]);
                (
                    Fill::Gap,
                    index,
                    reverse,
                    if reverse { p[0] } else { p[n] },
                    island,
                )
            }
        };
        emit(
            island,
            LocalPath::Line {
                fill,
                index,
                reverse,
            },
        );
        previous = Some(exit);
    }
}

// Compare fold count first, then total link length.
fn link(other: Option<Point>, end: Point, inside: Point, limit: i128) -> (u8, f64) {
    let Some(p) = other else { return (0, 0.) };
    let d = squared(end, p);
    let dot = (0..2)
        .map(|i| i128::from(end[i] - p[i]) * i128::from(inside[i] - end[i]))
        .sum::<i128>();
    (u8::from(d <= limit && dot < 0), (d as f64).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GapPath;

    fn gap(points: Segment) -> GapPath {
        GapPath {
            fill: crate::Fill::Gap,
            from_loop: false,
            equal_width_breaks: vec![],
            points: points.to_vec(),
            widths_um: vec![210],
        }
    }

    #[test]
    fn boundary_track_moves_to_free_side_of_a_short_pair_only_in_its_own_island() {
        let top = InfillPaths {
            width_um: 420,
            runs: vec![],
            segments: vec![
                [[0, 0], [5000, 0]],
                [[0, 380], [5000, 380]],
                [[0, -2000], [5000, -2000]],
            ],
        };
        // The probe near the end of row 0 would break the short transition to
        // row 1. The lower island must not count as a third column of this one.
        let gaps = GapPaths {
            paths: vec![
                gap([[0, -100], [100, -100]]),
                gap([[5000, -200], [4800, -200]]),
            ],
            top_count: 1,
        };
        let mut order = vec![];
        append(&mut order, [0, 0], &top, &[2, 3], &gaps);
        assert!(matches!(
            order.as_slice(),
            [
                LocalPath::Line {
                    fill: Fill::Gap,
                    index: 1,
                    ..
                },
                LocalPath::Line {
                    fill: Fill::Top,
                    index: 0,
                    reverse: false
                },
                LocalPath::Line {
                    fill: Fill::Top,
                    index: 1,
                    reverse: true
                },
                LocalPath::Line {
                    fill: Fill::Top,
                    index: 2,
                    ..
                },
            ]
        ));
    }

    #[test]
    fn unrelated_top_pass_cannot_steer_the_exit_of_a_locked_collection() {
        let gaps = GapPaths {
            paths: vec![gap([[1000, 500], [1700, 0]])],
            top_count: 1,
        };
        let route = |independent, studio: bool| {
            let mut rows = vec![[[0, 0], [1000, 0]]];
            let mut islands = vec![1];
            if independent {
                rows.push([[0, 3000], [1000, 3000]]);
                islands.push(2);
            }
            let top = InfillPaths {
                width_um: 420,
                runs: vec![],
                segments: rows,
            };
            let mut order = vec![];
            let sweep: Vec<_> = (0..top.segments.len())
                .map(|index| TopRowVisit {
                    index,
                    reverse: false,
                })
                .collect();
            visit(
                [0, 0],
                &top,
                &islands,
                &gaps,
                studio.then_some(sweep.as_slice()),
                |pass, path| {
                    if pass == Some(0) {
                        order.push(path)
                    }
                },
            );
            order
        };
        let alone = route(false, true);
        assert!(matches!(
            alone.as_slice(),
            [
                LocalPath::Line {
                    fill: Fill::Top,
                    ..
                },
                LocalPath::Line {
                    fill: Fill::Gap,
                    reverse: false,
                    ..
                },
            ]
        ));
        assert_eq!(route(true, true), alone);
        assert_ne!(route(true, false), alone);
    }

    #[test]
    fn gap_attachment_cannot_interrupt_a_rejoined_row() {
        let route = |reverse: bool, separation, islands: &[usize]| {
            let top = InfillPaths {
                width_um: 420,
                runs: vec![],
                segments: vec![[[-4000, 0], [0, 0]], [[separation, 0], [4000, 0]]],
            };
            let gaps = GapPaths {
                top_count: 1,
                paths: vec![gap([[-120, 300], [-80, 600]])],
            };
            let sweep = [usize::from(reverse), usize::from(!reverse)]
                .map(|index| TopRowVisit { index, reverse });
            let mut roles = vec![];
            visit([0, 0], &top, islands, &gaps, Some(&sweep), |_, path| {
                let LocalPath::Line { fill, .. } = path else {
                    unreachable!()
                };
                roles.push(fill);
            });
            roles
        };
        use Fill::{Gap, Top};
        // The closer outer tip is the negative end. The midpoint is
        // eligible only if the two strokes really are independent.
        assert_eq!(route(false, 0, &[2]), [Gap, Top, Top]);
        assert_eq!(route(true, 0, &[2]), [Top, Top, Gap]);
        assert_eq!(route(false, 0, &[1, 2]), [Top, Gap, Top]);
        assert_eq!(route(false, 1500, &[2]), [Top, Gap, Top]);
    }

    #[test]
    fn folds_are_only_penalised_on_short_links() {
        let fold = link(Some([0, 0]), [10, 0], [5, 1], 100);
        assert_eq!(fold, (1, 10.));
        assert_eq!(link(Some([0, 0]), [10, 0], [5, 1], 99), (0, 10.));
        assert_eq!(link(Some([0, 0]), [10, 0], [10, 1], 100), (0, 10.));
    }
}
