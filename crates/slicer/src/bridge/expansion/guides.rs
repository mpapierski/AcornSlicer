// SPDX-License-Identifier: AGPL-3.0-only
//! Directional sparse guides for PrintObject::bridge_over_infill.
//! Adapted from Studio v02.09.02.62, ClipperUtils::_clipper_pl_open
//! and ClipperBase::AddPathInternal (Bambu Lab, Prusa Research,
//! Angus Johnson and contributors).
use crate::{Point, Ring, Segment, geometry};
use pipeline::Result;
use std::collections::BTreeMap;

pub(super) fn clip(bank: &[Ring], chains: &[Ring]) -> Result<Vec<Segment>> {
    clipped(bank, chains, false)
}

// The orientation of a finite segment can affect rounded intersections in
// bridge construction. Only the automatic heading vote uses the skip edge.
fn clipped(bank: &[Ring], chains: &[Ring], voting: bool) -> Result<Vec<Segment>> {
    let mut joins = BTreeMap::new();
    let mut flips = vec![];
    let bounds = sweeps(chains, &mut joins, voting.then_some(&mut flips));
    let mut pieces = geometry::clip_guides(bank, &bounds)?;
    if !flips.is_empty() {
        // Keep the original open paths, clipping and output order. Reversing
        // a bound before clipping can change a rounded intersection. Only
        // identify unique, unchanged pieces of the affected bounds.
        let subset = geometry::clip_guides(bank, &flips)?;
        redirect(&mut pieces, &subset);
    }
    align(&mut pieces, &mut joins);
    let order = if voting && !joins.is_empty() {
        let continued: Vec<_> = bounds
            .into_iter()
            .filter(|b| carries_side(bank, b, &pieces, &joins))
            .collect();
        if !continued.is_empty() {
            // The piece at the turn has already been reversed. Match only
            // the unchanged, unique pieces farther down the same bound.
            redirect(&mut pieces, &geometry::clip_guides(bank, &continued)?);
        }
        joined_order(&pieces, &joins)
    } else {
        None
    };
    Ok((0..pieces.len())
        .map(|i| &pieces[order.as_ref().map_or(i, |indices| indices[i])])
        .flat_map(|run| run.array_windows().copied())
        .filter(|[a, b]| a != b)
        .collect())
}

/// Provisional sparse chains for the next layer's bridge direction and
/// expansion. Only deposited paths can establish actual contact.
#[derive(Default, Hash)]
pub struct DirectionGuides {
    pub(super) chains: pipeline::Artifact<Vec<Ring>>,
    pub pitch_nm: i64,
    pub on_lattice: bool,
}

impl DirectionGuides {
    pub fn segments(&self) -> usize {
        self.chains
            .iter()
            .map(|chain| chain.len().saturating_sub(1))
            .sum()
    }
}

#[derive(Hash)]
pub(super) struct Project;

impl pipeline::Stage for Project {
    type Input = Option<(
        pipeline::Artifact<crate::SparseContours>,
        pipeline::Artifact<crate::ConnectedInfill>,
        crate::connect::SparseGrid,
    )>;
    type Output = DirectionGuides;
    const NAME: &'static str = "Direction guides";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        "Bridge direction and anchors · 10 nm intersections and returns".into()
    }

    fn run(&self, input: &Self::Input) -> Result<Self::Output> {
        let Some((contours, paths, grid)) = input else {
            return Ok(DirectionGuides::default());
        };
        let chains = grid.chains(contours, paths);
        Ok(DirectionGuides {
            pitch_nm: grid.pitch_nm(),
            on_lattice: chains.is_some(),
            chains: pipeline::Artifact::new(
                chains.unwrap_or_else(|| working_chains(&paths.chains, &contours.inner)),
            ),
        })
    }

    fn bytes(out: &DirectionGuides) -> usize {
        out.chains.capacity() * size_of::<Ring>()
            + out
                .chains
                .iter()
                .map(|c| c.capacity() * size_of::<Point>())
                .sum::<usize>()
    }
}

pub(super) fn angle_index(
    bank: &geometry::FineRegions,
    paths: &crate::ConnectedInfill,
    detail: &super::GuideDetail,
) -> Result<Option<super::index::Index>> {
    let corners;
    let projected = match detail {
        super::GuideDetail::Corners(turns) => {
            corners = working_chains(&paths.chains, turns);
            &corners
        }
        super::GuideDetail::Grid { chains, .. } => &**chains,
    };
    let edges = clipped(bank.working_rings(), projected, true)?;
    Ok((!edges.is_empty()).then(|| super::index::Index::from_grid(&edges)))
}

fn working_chains(chains: &[Ring], turns: &geometry::FineRegions) -> Vec<Ring> {
    let scale = geometry::FinePolygons::UNITS_PER_UM;
    let mut corners = BTreeMap::new();
    for &p in turns.working_rings().iter().flatten() {
        let um = p.map(|x| (x as f64 / scale as f64).round() as i64);
        corners
            .entry(um)
            .and_modify(|candidate| {
                if *candidate != Some(p) {
                    *candidate = None
                }
            })
            .or_insert(Some(p));
    }
    chains
        .iter()
        .map(|chain| {
            chain
                .iter()
                .enumerate()
                .map(|(i, &point)| {
                    if i > 0
                        && i + 1 < chain.len()
                        && let Some(&Some(p)) = corners.get(&point)
                    {
                        return p;
                    }
                    point.map(|x| x * scale)
                })
                .collect()
        })
        .collect()
}

type Joins = BTreeMap<Point, Vec<usize>>;

// When two bounds meet inside the bank, Clipper's AppendPolygon
// keeps the earlier output record. The sweep encounters higher Y
// coordinates first. Change only the traversal of an existing piece.
// A cropped or ambiguous junction must not create a new guide.
fn align(pieces: &mut [Ring], joins: &mut Joins) {
    if joins.is_empty() {
        return;
    }
    let mut order = vec![];
    for (i, piece) in pieces.iter().enumerate() {
        let mut linked = false;
        for end in [&piece[0], piece.last().unwrap()] {
            if let Some(ids) = joins.get_mut(end) {
                ids.push(i);
                linked = true;
            }
        }
        if linked {
            order.push((
                std::cmp::Reverse(piece.iter().map(|p| p[1]).max().unwrap()),
                i,
            ));
        }
    }
    order.sort_unstable();
    let mut seen = vec![false; pieces.len()];
    let mut stack = Vec::new();
    for (_, root) in order {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        stack.push(root);
        while let Some(i) = stack.pop() {
            for (p, start) in [(pieces[i][0], true), (*pieces[i].last().unwrap(), false)] {
                let Some(&[a, b]) = joins.get(&p).map(Vec::as_slice) else {
                    continue;
                };
                let other = if a == i { b } else { a };
                if !seen[other] {
                    if (pieces[other][0] == p) == start {
                        pieces[other].reverse();
                    }
                    seen[other] = true;
                    stack.push(other);
                }
            }
        }
    }
}

// Clipper 6 walks open paths from each local maximum in Y. The left
// bound is prepended and the right bound appended, then BuildResult2
// visits the output backwards. This can reverse only part of a chain.
// Split at Y minima so the clipper sees complete turns, while keeping
// the extrusion chains used for printing untouched.
fn sweeps(chains: &[Ring], joins: &mut Joins, mut flips: Option<&mut Vec<Ring>>) -> Vec<Ring> {
    let mut out = vec![];
    for chain in chains.iter().filter(|c| c.len() > 1) {
        let mut start = 0;
        let mut descending = false;
        for i in 1..chain.len() {
            if chain[i][1] == chain[i - 1][1] {
                continue;
            }
            if descending && chain[i][1] > chain[i - 1][1] {
                out.push(orient(chain, start, i - 1, flips.as_deref_mut()));
                start = i - 1;
                joins.entry(chain[start]).or_default();
            }
            descending = chain[i][1] < chain[i - 1][1];
        }
        out.push(orient(chain, start, chain.len() - 1, flips.as_deref_mut()));
    }
    out
}

// Clipper 6 AppendPolygon transfers the surviving side to the other
// active edge of the absorbed record. If the descending arm is cut after
// the turn, IntersectEdges clears its output index but preserves its side
// for later entries. A cut before the merge leaves no edge to update.
// Restrict this to a terminal bound, with no second turn to resolve.
fn carries_side(bank: &[Ring], bound: &[Point], pieces: &[Ring], joins: &Joins) -> bool {
    let last = bound.len() - 1;
    let forward = bound[0][1] > bound[last][1];
    let (turn, next, end) = if forward {
        (bound[0], bound[1], bound[last])
    } else {
        (bound[last], bound[last - 1], bound[0])
    };
    let Some(&[a, b]) = joins.get(&turn).map(Vec::as_slice) else {
        return false;
    };
    if a == b || turn[1] == end[1] || joins.contains_key(&end) {
        return false;
    }
    [a, b].into_iter().any(|id| {
        let part = &pieces[id];
        if part.len() < 2 {
            return false;
        }
        let last = part.len() - 1;
        let (p, q, exit, before_exit) = if forward {
            (part[last], part[last - 1], part[0], part[1])
        } else {
            (part[0], part[1], part[last], part[last - 1])
        };
        // A reversed edge at the join identifies the absorbed bound.
        if p != turn || q != next || exit == end {
            return false;
        }
        if exit[1] != p[1] {
            return exit[1] < p[1];
        }
        // Only resolve equal Y for a point maximum followed by a cut
        // through a horizontal bank edge. A sloped crossing can round
        // to the same Y, and two horizontal events may interleave.
        before_exit[1] > p[1]
            && next[1] > p[1]
            && bank
                .iter()
                .flat_map(|r| geometry::edges(r))
                .any(|[[x, y], [u, v]]| {
                    y == p[1] && v == p[1] && x.min(u) < exit[0] && exit[0] < x.max(u)
                })
    })
}

// Clipper 6 AppendPolygon keeps the earlier output slot. BuildResult2
// enumerates each surviving record as one path, so edges on the far
// side of a turn precede later records even if the sweep found them
// afterward. This order resolves equal nearest-guide distances.
// Only permute complete, already oriented records. Never add a link.
fn joined_order(pieces: &[Ring], joins: &Joins) -> Option<Vec<usize>> {
    let neighbor = |i: usize, before: bool| {
        let path = &pieces[i];
        let p = if before { path[0] } else { *path.last()? };
        let &[a, b] = joins.get(&p)?.as_slice() else {
            return None;
        };
        let other = if a == i { b } else { a };
        let next = &pieces[other];
        let q = if before { *next.last()? } else { next[0] };
        (p == q).then_some(other)
    };
    let mut seen = vec![false; pieces.len()];
    let mut order = Vec::with_capacity(pieces.len());
    for first in 0..pieces.len() {
        if seen[first] {
            continue;
        }
        let mut i = first;
        while let Some(prev) = neighbor(i, true) {
            if prev == first || seen[prev] {
                return None;
            }
            i = prev;
        }
        loop {
            if seen[i] {
                return None;
            }
            seen[i] = true;
            order.push(i);
            let Some(next) = neighbor(i, false) else {
                break;
            };
            i = next;
        }
    }
    Some(order)
}

// Skip ambiguous coincident pieces, including duplicates in the opposite
// direction. The only possible operation is reversing a whole existing run.
fn redirect(pieces: &mut [Ring], subset: &[Ring]) {
    let mut unique = BTreeMap::new();
    for (i, piece) in pieces.iter().enumerate() {
        unique
            .entry(piece)
            .and_modify(|id| *id = None)
            .or_insert(Some(i));
    }
    let mut reverse = vec![];
    for part in subset {
        if let Some(&Some(id)) = unique.get(part) {
            let other: Ring = part.iter().rev().copied().collect();
            if !unique.contains_key(&other) {
                reverse.push(id);
            }
        }
    }
    reverse.sort_unstable();
    reverse.dedup();
    for i in reverse {
        pieces[i].reverse();
    }
}

// Clipper 6 FindNextLocMin / ProcessBound, clipper.cpp:625–682.
// An open path has a skipped edge from its last vertex to its first.
// When a bound continues below that edge, it restarts as a right
// bound. If both ends form one horizontal maximum through the skip,
// the two descending edges determine its left side together.
fn skip_reversal(
    chain: &[Point],
    start: usize,
    end: usize,
    left: usize,
    right: usize,
) -> Option<bool> {
    let a = chain[0];
    let b = *chain.last()?;
    let head = start == 0 && left == start && right < end;
    let tail = end + 1 == chain.len() && right == end && left > start;
    if a == b || !(head || tail) {
        return None;
    }
    if a[1] == b[1] {
        let i = chain.iter().position(|p| p[1] != a[1])?;
        let j = chain.iter().rposition(|p| p[1] != b[1])?;
        let head_x = chain[i - 1][0];
        let tail_x = chain[j + 1][0];
        return (chain[i][1] < a[1] && chain[j][1] < b[1] && head_x != tail_x)
            .then_some(head_x > tail_x);
    }
    if tail && b[1] < a[1] {
        return Some(false);
    }
    // With a leading horizontal after a nonhorizontal skip, ProcessBound
    // can reverse that edge alone. This is ambiguous for an intact path.
    (head && a[1] < b[1] && right == 0).then_some(true)
}

fn orient(chain: &[Point], start: usize, end: usize, flips: Option<&mut Vec<Ring>>) -> Ring {
    let mut run = chain[start..=end].to_vec();
    let n = run.len();
    let peak = run.iter().map(|p| p[1]).max().unwrap();
    let first = run.iter().position(|p| p[1] == peak).unwrap();
    let last = run.iter().rposition(|p| p[1] == peak).unwrap();
    let reverse = if first == 0 && last == n - 1 {
        true
    } else if first != last {
        run[first][0] < run[last][0]
    } else {
        let prev = if first > 0 {
            run[first - 1]
        } else {
            *chain.last().unwrap()
        };
        let next = if last + 1 < n {
            run[last + 1]
        } else {
            chain[0]
        };
        geometry::cross(prev, run[first], next) < 0
    };
    if reverse {
        run.reverse();
    }
    if let Some(flips) = flips
        && skip_reversal(chain, start, end, start + first, start + last)
            .is_some_and(|new| new != reverse)
    {
        flips.push(run.clone());
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank(y: i64) -> Ring {
        vec![[0, y], [10000, y], [10000, 10000], [0, 10000]]
    }

    #[test]
    fn only_unique_interior_turns_supply_submicron_tangents() {
        let inset = |r: Ring| {
            geometry::FinePolygons::new(&[r])
                .grow(-0.25)
                .unwrap()
                .grid()
        };
        let turns = inset(vec![[0, 0], [4000, 0], [3000, 4000], [0, 4000]]);
        let chain = vec![[0, 4000], [0, 0], [4000, 0], [3000, 4000]];
        let paths = std::slice::from_ref(&chain);
        let projected = working_chains(paths, &turns);
        // The free ends coincide with rounded corners too. Keep them fixed.
        assert_eq!(
            projected[0],
            [[0, 400000], [25, 25], [399968, 25], [300000, 400000]]
        );

        // Distinct islands can share a rounded vertex without touching.
        let other = inset(vec![[-4000, -4000], [0, -4000], [0, 0], [-4000, 0]]);
        let both = geometry::FineRegions::combine(vec![turns, other]);
        let ambiguous = working_chains(paths, &both);
        assert_eq!(ambiguous[0][1], [0, 0]);
        assert_eq!(ambiguous[0][2], projected[0][2]);
    }

    #[test]
    fn clipping_a_sloped_free_end_uses_both_coordinates_from_the_same_crossing() {
        let bank = vec![vec![
            [400140, 540000],
            [700000, 540000],
            [700000, 850000],
            [500140, 850000],
            [500140, 550000],
        ]];
        let body = vec![vec![[7200, 5200], [7200, 8600], [3800, 8600], [3800, 5200]]];
        let vote = |x| {
            let paths = vec![vec![
                [x, 542772],
                [-1265, 542772],
                [-10000, 700000],
                [-1544, 814158],
                [1000000, 814158],
            ]];
            let edges = clipped(&bank, &paths, true).unwrap();
            let index = super::super::index::Index::from_grid(&edges);
            (
                edges.len(),
                super::super::samples(&body, &index).sweep().axis.0,
            )
        };
        // The 10 nm free end lies just outside the bank. Retaining
        // the µm crossing with the 10 nm row invents a second guide.
        assert_eq!(vote(427720), (1, 90000));
        assert_eq!(vote(428000), (2, 30000));
    }

    #[test]
    fn clipping_a_turn_retains_all_its_edges_but_never_crosses_a_hole() {
        let hole = vec![[4000, 500], [4000, 4000], [6000, 4000], [6000, 500]];
        let chain = vec![[1000, 1000], [9000, 1000], [9000, 8000], [1000, 8000]];
        let mut edges = clip(&[bank(0), hole], std::slice::from_ref(&chain)).unwrap();
        edges.sort_unstable();
        assert_eq!(
            edges,
            [
                [[1000, 1000], [4000, 1000]],
                [[6000, 1000], [9000, 1000]],
                [[9000, 1000], [9000, 8000]],
                [[9000, 8000], [1000, 8000]]
            ]
        );
    }

    #[test]
    fn open_bounds_share_the_first_sweep_direction_only_through_a_surviving_turn() {
        let path = vec![
            [9000, 6000],
            [9000, 2000],
            [4000, 2000],
            [4000, 9000],
            [1000, 9000],
            [1000, 0],
        ];
        let chains = std::slice::from_ref(&path);
        let mut whole = clip(&[bank(-1000)], chains).unwrap();
        let mut expected = path.array_windows().copied().collect::<Vec<_>>();
        expected.sort_unstable();
        whole.sort_unstable();
        assert_eq!(whole, expected);

        let mut pieces = clip(&[bank(3000)], chains).unwrap();
        pieces.sort_unstable();
        assert_eq!(
            pieces,
            [
                [[1000, 9000], [1000, 3000]],
                [[4000, 3000], [4000, 9000]],
                [[4000, 9000], [1000, 9000]],
                [[9000, 3000], [9000, 6000]]
            ]
        );
    }

    #[test]
    fn a_skipped_horizontal_joins_both_end_peaks_for_the_vote_only() {
        // Clipper 6 intersection_pl. The open ends share a maximum
        // through the skipped edge, even if the bank crops their tips.
        let path = vec![
            [0, 3000],
            [2800, 3000],
            [4200, 1000],
            [5800, 1000],
            [7200, 3000],
            [10000, 3000],
        ];
        for chain in [path.clone(), path.into_iter().rev().collect()] {
            for y in [0, 2000] {
                let area = vec![vec![[500, y], [9500, y], [9500, 6000], [500, 6000]]];
                let paths = std::slice::from_ref(&chain);
                let mut votes = clipped(&area, paths, true).unwrap();
                let mut finite = clip(&area, paths).unwrap();
                votes.sort_unstable();
                assert!(votes.iter().all(|[a, b]| a[0] < b[0]));
                assert_eq!(votes.first().unwrap()[0], [500, 3000]);
                assert_eq!(votes.last().unwrap()[1], [9500, 3000]);
                assert_eq!(votes.len(), if y == 0 { 5 } else { 4 });
                // Construction still sees its original directed clips.
                for segment in &mut finite {
                    segment.reverse();
                }
                finite.sort_unstable();
                assert_eq!(finite, votes);
            }
        }
    }

    #[test]
    fn a_terminal_right_bound_keeps_its_direction_when_the_return_is_cut() {
        let path = vec![
            [0, 3000],
            [3000, 3000],
            [4000, 0],
            [6000, 0],
            [7000, 1000],
            [10000, 1000],
        ];
        let mut edges = clipped(&[bank(200)], &[path], true).unwrap();
        edges.sort_unstable();
        assert_eq!(
            edges,
            [
                [[3000, 3000], [0, 3000]],
                [[3933, 200], [3000, 3000]],
                [[6200, 200], [7000, 1000]],
                [[7000, 1000], [10000, 1000]]
            ]
        );
    }

    fn two_peaks() -> Ring {
        vec![
            [4000, 6000],
            [5000, 6000],
            [3000, 4000],
            [2000, 5000],
            [1000, 5000],
            [1000, 1000],
            [6000, 1000],
        ]
    }

    #[test]
    fn only_a_bound_still_active_at_the_turn_inherits_its_side_after_a_hole() {
        let mut path = two_peaks();
        for _ in 0..2 {
            for y in [3999, 4000, 4001] {
                let hole = vec![[500, y], [1500, y], [1500, 500], [500, 500]];
                let masks = [bank(0), hole];
                let paths = std::slice::from_ref(&path);
                let mut voted = clipped(&masks, paths, true).unwrap();
                let mut built = clip(&masks, paths).unwrap();
                let tail = [[1500, 1000], [6000, 1000]];
                assert!(built.contains(&tail));
                assert!(voted.contains(&if y > 4000 { tail } else { [tail[1], tail[0]] }));
                for edges in [&mut voted, &mut built] {
                    for edge in edges.iter_mut() {
                        edge.sort_unstable();
                    }
                    edges.sort_unstable();
                }
                assert_eq!(voted, built);
            }
            path.reverse();
        }
    }

    #[test]
    fn a_horizontal_exit_at_the_same_level_as_a_horizontal_turn_can_come_first() {
        for y in [5999, 6000, 6001] {
            let path = vec![
                [4000, 7000],
                [1000, 7000],
                [1000, 6000],
                [4000, 6000],
                [4500, 6600],
                [8000, 6600],
                [8300, y],
                [11000, y],
                [11000, 4000],
                [1000, 4000],
            ];
            let result = clipped(&[bank(0)], &[path], true).unwrap();
            let [a, b] = [[1000, 4000], [10000, 4000]];
            assert!(result.contains(&if y < 6000 { [b, a] } else { [a, b] }));
        }
    }

    #[test]
    fn clipped_bounds_are_visited_in_the_surviving_record() {
        let path = two_peaks();
        let separate = vec![[6500, 5500], [8500, 5500]];
        let mut expected = path
            .array_windows()
            .rev()
            .map(|&[a, b]| [b, a])
            .collect::<Vec<_>>();
        expected.push([[8500, 5500], [6500, 5500]]);
        let mut input = [path, separate];
        for _ in 0..2 {
            assert_eq!(clipped(&[bank(0)], &input, true).unwrap(), expected);
            input[0].reverse();
        }
    }

    #[test]
    fn coincident_pieces_have_no_unique_vote_direction() {
        let a = vec![[0, 0], [2000, 0]];
        let b = vec![[0, 1000], [3000, 1000]];
        let mut pieces = vec![
            a.clone(),
            a.clone(),
            b.clone(),
            b.iter().rev().copied().collect(),
        ];
        let original = pieces.clone();
        redirect(&mut pieces, &[a, b]);
        assert_eq!(pieces, original);
    }

    #[test]
    fn horizontal_open_paths_reverse_without_changing_the_printable_strokes() {
        let input = vec![
            vec![[1000, 1000], [9000, 1000]],
            vec![[9000, 2000], [1000, 2000]],
        ];
        let mut edges = clip(&[bank(0)], &input).unwrap();
        edges.sort_unstable_by_key(|s| s[0][1]);
        assert_eq!(
            edges,
            [[[9000, 1000], [1000, 1000]], [[1000, 2000], [9000, 2000]]]
        );
        assert_eq!(input[0][0], [1000, 1000]);
    }
}
