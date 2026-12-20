// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PerimeterGenerator.cpp
//! (traverse_loops) and GCode.cpp (island grouping and extrude_infill).
//! Use local path references and fixed visit endpoints. No machine state,
//! placement, neighbouring visits or emitted moves enter the search.
mod walls;

use super::{Candidate, Fill, LayerPaths, LocalPath, shorten_run, squared, travel_length};
use crate::{Point, WallNesting};

// At most 9,216 subset/end states with two orientations per path.
pub(super) const EXACT_LIMIT: usize = 9;

fn sparse(p: &Candidate) -> bool {
    matches!(
        p.path,
        LocalPath::Line {
            fill: Fill::Sparse,
            ..
        }
    )
}

fn shorten_sparse(paths: &mut [Candidate]) {
    let mut trial = Vec::new();
    let last = paths.len() - 1;
    let mut i = 1;
    while i < last {
        if !sparse(&paths[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < last && sparse(&paths[i]) {
            i += 1;
        }
        let span = &mut paths[start - 1..=i];
        if i - start <= EXACT_LIMIT {
            exact(span, &[0; EXACT_LIMIT]);
        } else {
            shorten_run(span, &mut trial);
        }
    }
}

// A subset/end table can answer both a fixed-neighbour query and one
// query per free endpoint. One bit covers both directions of an open path.
struct Subsets {
    choices: Vec<Candidate>,
    table: Vec<(f64, usize)>,
    orientations: usize,
    full: usize,
}

impl Subsets {
    fn endings(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.table[self.full * self.choices.len()..]
            .iter()
            .enumerate()
            .filter_map(|(i, &(cost, _))| cost.is_finite().then_some((i, cost)))
    }

    fn trace(&self, mut i: usize, out: &mut [Candidate]) {
        let mut mask = self.full;
        for path in out.iter_mut().rev() {
            *path = self.choices[i];
            let prev = self.table[mask * self.choices.len() + i].1;
            mask ^= 1 << (i / self.orientations);
            i = prev;
        }
    }
}

fn subsets(
    paths: &[Candidate],
    required: &[usize; EXACT_LIMIT],
    reversible: bool,
    from: Option<Point>,
    backwards: bool,
) -> Subsets {
    let n = paths.len();
    debug_assert!((1..=EXACT_LIMIT).contains(&n));
    let orientations = if reversible { 2 } else { 1 };
    let mut choices = Vec::with_capacity(orientations * n);
    for &path in paths {
        choices.push(path);
        if reversible {
            let mut reversed = path;
            reversed.reverse();
            choices.push(reversed);
        }
    }
    let enter = |p: &Candidate| if backwards { p.end } else { p.start };
    let leave = |p: &Candidate| if backwards { p.start } else { p.end };
    let count = choices.len();
    let bit = |i: usize| 1usize << (i / orientations);
    let full = (1 << n) - 1;
    let mut table = vec![(f64::INFINITY, 0usize); (full + 1) * count];
    let mut links = Vec::with_capacity(count * count);
    for (i, p) in choices.iter().enumerate() {
        if required[i / orientations] == 0 {
            table[bit(i) * count + i].0 = from.map_or(0., |at| distance(at, enter(p)));
        }
        links.extend(choices.iter().map(|q| distance(leave(p), enter(q))));
    }
    for mask in 1..full {
        for (i, row) in links.chunks_exact(count).enumerate() {
            let cost = table[mask * count + i].0;
            if !cost.is_finite() {
                continue;
            }
            for (j, &link) in row.iter().enumerate() {
                if mask & bit(j) != 0 || required[j / orientations] & !mask != 0 {
                    continue;
                }
                let next = &mut table[(mask | bit(j)) * count + j];
                let candidate = cost + link;
                if candidate < next.0 {
                    *next = (candidate, i);
                }
            }
        }
    }
    Subsets {
        choices,
        table,
        orientations,
        full,
    }
}

fn exact(span: &mut [Candidate], required: &[usize; EXACT_LIMIT]) {
    let n = span.len() - 2;
    let search = subsets(
        &span[1..=n],
        required,
        sparse(&span[1]),
        Some(span[0].end),
        false,
    );
    let mut best = travel_length(span);
    let mut end = None;
    for (i, internal) in search.endings() {
        let cost = internal + distance(search.choices[i].end, span[n + 1].start);
        if best - cost > 1e-6 {
            best = cost;
            end = Some(i);
        }
    }
    if let Some(i) = end {
        search.trace(i, &mut span[1..=n]);
    }
}

// For a free entry, walk the transposed graph from the next fixed path.
// Reversing the search direction never reverses a deposited wall.
pub(super) fn boundary(
    window: &[Candidate],
    tree: &WallNesting,
    neighbour: Option<Point>,
    prefix: bool,
) -> Vec<Vec<Candidate>> {
    let walls = matches!(window[0].path, LocalPath::Wall { .. });
    let mut required = [0; EXACT_LIMIT];
    if walls {
        for &root in &tree.roots {
            walls::prerequisites(root, tree, window, &mut required);
        }
        if prefix {
            let forward = required;
            for (i, mask) in required.iter_mut().enumerate() {
                *mask = 0;
                for (j, &deps) in forward.iter().enumerate() {
                    if deps & (1 << i) != 0 {
                        *mask |= 1 << j;
                    }
                }
            }
        }
    }
    let search = subsets(window, &required, !walls, neighbour, prefix);
    search
        .endings()
        .map(|(i, _)| {
            let mut paths = window.to_vec();
            search.trace(i, &mut paths);
            if prefix {
                paths.reverse();
            }
            paths
        })
        .collect()
}

// Contours follow their children. A hole grows with each inset, so
// traversal there is parent first. Never flip a closed wall.
fn visit(
    index: usize,
    tree: &WallNesting,
    walls: &[Candidate],
    anchors: [LocalPath; 2],
    out: &mut Vec<Candidate>,
) {
    let node = &tree.nodes[index];
    let wall = walls[index];
    let fixed = anchors.contains(&wall.path);
    if node.hole && !fixed {
        out.push(wall);
    }
    let mut children = node.children.clone();
    while !children.is_empty() {
        let at = out.last().map_or(wall.start, |p| p.end);
        let nearest = children
            .iter()
            .enumerate()
            .min_by_key(|&(_, &i)| (squared(at, walls[i].start), i))
            .unwrap()
            .0;
        let child = children.swap_remove(nearest);
        visit(child, tree, walls, anchors, out);
    }
    if !node.hole && !fixed {
        out.push(wall);
    }
}

fn distance(a: Point, b: Point) -> f64 {
    (squared(a, b) as f64).sqrt()
}

// Studio chains infill collections after the perimeters. A sparse chain
// can fit between complete solid passes, never inside one. Do not cross
// a wall (including another island's walls), bridge or skin to get there.
fn place_chains(paths: &mut [Candidate], solids: &crate::SolidPaths) {
    if solids.paths.is_empty() {
        return;
    }
    let pass = |p: &Candidate| p.solid_index().map(|i| solids.paths[i].pass);
    let last = paths.len() - 1;
    let mut begin = 1;
    for i in 1..last {
        let p = paths[i];
        if !sparse(&p) {
            if pass(&p).is_none() {
                begin = i + 1;
            }
            continue;
        }
        let left = paths[i - 1].end;
        let right = paths[i + 1].start;
        let mut best = distance(left, p.start) + distance(p.end, right) - distance(left, right);
        let mut target = None;
        for j in begin.max(i.saturating_sub(128))..i {
            if pass(&paths[j]).is_some_and(|id| pass(&paths[j - 1]) == Some(id)) {
                continue;
            }
            let a = paths[j - 1].end;
            let b = paths[j].start;
            let forward = distance(a, p.start) + distance(p.end, b);
            let reverse = distance(a, p.end) + distance(p.start, b);
            let added = forward.min(reverse) - distance(a, b);
            if best - added > 1e-6 {
                best = added;
                target = Some((j, reverse < forward));
            }
        }
        if let Some((j, reverse)) = target {
            paths[j..=i].rotate_right(1);
            if reverse {
                paths[j].reverse();
            }
        }
    }
}

// Insert a complete island at the cheapest break between existing runs.
// The first and last blocks are the immutable endpoints of this visit.
fn insert(blocks: &mut Vec<Vec<Candidate>>, island: Vec<Candidate>) {
    if island.is_empty() {
        return;
    }
    let entry = island[0].start;
    let exit = island.last().unwrap().end;
    let mut best = (f64::INFINITY, 1);
    for (i, [left, right]) in blocks.array_windows().enumerate() {
        let a = left.last().unwrap().end;
        let b = right[0].start;
        let added = distance(a, entry) + distance(exit, b) - distance(a, b);
        if added < best.0 {
            best = (added, i + 1);
        }
    }
    blocks.insert(best.1, island);
}

pub(super) fn improve(paths: &mut [Candidate], input: &LayerPaths, tree: &WallNesting) {
    shorten_sparse(paths);
    if tree.roots.is_empty() || input.walls.loops.len() < 2 {
        place_chains(paths, &input.solids);
        return;
    }
    let first = paths[0];
    let last = paths[paths.len() - 1];
    let mut walls = paths[..input.walls.loops.len()].to_vec();
    walls.sort_unstable_by_key(|p| match p.path {
        LocalPath::Wall { index, .. } => index,
        _ => unreachable!(),
    });
    let mut groups = Vec::with_capacity(tree.roots.len());
    for &root in &tree.roots {
        let mut group = vec![];
        visit(root, tree, &walls, [first.path, last.path], &mut group);
        groups.push(group);
    }
    let fill = &paths[walls.len()..];
    // Keep an independent walls-only candidate even when a bridge spans
    // two contours and cannot safely be assigned to a single island.
    let mut nested = vec![
        vec![first],
        if fill.is_empty() {
            vec![last]
        } else {
            fill.to_vec()
        },
    ];
    for group in &groups {
        insert(&mut nested, group.clone());
    }
    let grouped = group_fill(groups, fill, first, last, tree, &input.walls);
    place_chains(paths, &input.solids);
    let mut best = travel_length(paths);
    for blocks in std::iter::once(nested).chain(grouped) {
        let mut route: Vec<_> = blocks.into_iter().flatten().collect();
        debug_assert_eq!(route.len(), paths.len());
        shorten_sparse(&mut route);
        place_chains(&mut route, &input.solids);
        let cost = travel_length(&route);
        if best - cost > 1e-6 {
            paths.copy_from_slice(&route);
            best = cost;
        }
    }
    // Preserve the winning candidate on ties, including its island
    // assignments, fill order and both oriented visit endpoints.
    walls::refine(paths, tree);
}

// Preserve the exact relative order of bridges, skins and solids.
// Put each island's walls before its first such run and its sparse
// chains after its last. Islands without those roles can move as units.
fn group_fill(
    mut groups: Vec<Vec<Candidate>>,
    fill: &[Candidate],
    first: Candidate,
    last: Candidate,
    tree: &WallNesting,
    walls: &crate::WallPaths,
) -> Option<Vec<Vec<Candidate>>> {
    if groups.len() < 2 || fill.len() < 2 {
        return None;
    }
    let mut runs: Vec<(usize, Vec<Candidate>)> = vec![];
    let mut remaining = vec![0; groups.len()];
    let mut chains = vec![vec![]; groups.len()];
    for &p in &fill[..fill.len() - 1] {
        let i = tree.island(p.start, walls)?;
        if tree.island(p.end, walls)? != i {
            return None;
        }
        if sparse(&p) {
            chains[i].push(p);
        } else {
            if runs.last().is_none_or(|r| r.0 != i) {
                runs.push((i, vec![]));
                remaining[i] += 1;
            }
            runs.last_mut().unwrap().1.push(p);
        }
    }
    let mut blocks = vec![vec![first]];
    for (i, mut run) in runs {
        let mut block = std::mem::take(&mut groups[i]);
        block.append(&mut run);
        remaining[i] -= 1;
        if remaining[i] == 0 {
            block.append(&mut chains[i]);
        }
        blocks.push(block);
    }
    blocks.push(vec![last]);
    for (mut group, mut infill) in groups.into_iter().zip(chains) {
        group.append(&mut infill);
        insert(&mut blocks, group);
    }
    Some(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(fill: Fill, index: usize, start: Point, end: Point) -> Candidate {
        Candidate {
            path: LocalPath::Line {
                fill,
                index,
                reverse: false,
            },
            start,
            end,
        }
    }

    #[test]
    fn sparse_subset_search_matches_all_permutations_and_orientations() {
        fn exhaustive(from: Point, paths: &mut [Candidate], to: Point) -> f64 {
            if paths.is_empty() {
                return distance(from, to);
            }
            let mut best = f64::INFINITY;
            for i in 0..paths.len() {
                paths.swap(0, i);
                for _ in 0..2 {
                    let p = paths[0];
                    best =
                        best.min(distance(from, p.start) + exhaustive(p.end, &mut paths[1..], to));
                    paths[0].reverse();
                }
                paths.swap(0, i);
            }
            best
        }
        let mut paths = [
            line(Fill::Bottom, 0, [-2, 0], [0, 0]),
            line(Fill::Sparse, 0, [48, 3], [50, 24]),
            line(Fill::Sparse, 1, [4, 25], [2, 1]),
            line(Fill::Sparse, 2, [11, 12], [35, 18]),
            line(Fill::Sparse, 3, [44, 13], [22, 17]),
            line(Fill::Sparse, 4, [25, 30], [8, 24]),
            line(Fill::Sparse, 5, [50, 0], [70, 0]),
        ];
        let original = paths;
        let optimum = exhaustive(paths[0].end, &mut paths[1..6], original[6].start);
        shorten_sparse(&mut paths);
        assert!((travel_length(&paths) - optimum).abs() < 1e-6);
        assert_eq!(paths[0].path, original[0].path);
        assert_eq!(paths[6].path, original[6].path);
        let routed = paths.map(|p| p.path);
        shorten_sparse(&mut paths);
        assert_eq!(paths.map(|p| p.path), routed);
    }

    #[test]
    fn sparse_insertion_respects_the_wall_and_the_complete_solid_pass() {
        let mut paths = [
            line(Fill::Top, 0, [0, 1], [0, 0]),
            Candidate {
                path: LocalPath::Wall { index: 0, seam: 0 },
                start: [1, 0],
                end: [1, 0],
            },
            line(Fill::Solid, 0, [10, 0], [0, 0]),
            line(Fill::Solid, 1, [10, 0], [50, 0]),
            line(Fill::Sparse, 0, [9, 0], [0, 0]),
            line(Fill::Sparse, 1, [51, 0], [60, 0]),
        ];
        let solids = crate::SolidPaths {
            paths: paths[2..4]
                .iter()
                .map(|p| crate::SolidPath {
                    points: vec![p.start, p.end],
                    width_um: 420,
                    pass: 0,
                    vertical: true,
                    from_loop: false,
                    floating: vec![false],
                })
                .collect(),
            ..Default::default()
        };
        let before = paths;
        place_chains(&mut paths, &solids);
        assert!(travel_length(&paths) < travel_length(&before));
        let mut inserted = before[4];
        inserted.reverse();
        assert_eq!(
            paths.map(|p| p.path),
            [
                before[0], before[1], inserted, before[2], before[3], before[5]
            ]
            .map(|p| p.path)
        );
    }
}
