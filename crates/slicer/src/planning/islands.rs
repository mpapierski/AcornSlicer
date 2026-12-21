// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PerimeterGenerator.cpp
//! (traverse_loops) and GCode.cpp (island grouping and extrude_infill).
//! Use local path references and directed island visits. No machine state,
//! placement, neighbouring visits or emitted moves enter the search.
mod walls;

use super::{Candidate, Fill, LayerPaths, LocalPath, shorten_run, squared, travel_length};
use crate::{Point, WallNesting};

// At most 9,216 subset/end states with two orientations per path.
pub(super) const EXACT_LIMIT: usize = 9;

fn gap(p: &Candidate) -> bool {
    !p.fixed_gap
        && matches!(
            p.path,
            LocalPath::Line {
                fill: Fill::Gap,
                ..
            }
        )
}

fn sparse(p: &Candidate) -> bool {
    matches!(
        p.path,
        LocalPath::Line {
            fill: Fill::Sparse,
            ..
        }
    )
}

fn shorten_chains(paths: &mut [Candidate]) {
    let mut trial = Vec::new();
    let last = paths.len() - 1;
    let mut i = 1;
    while i < last {
        if !sparse(&paths[i]) && !gap(&paths[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < last && (sparse(&paths[i]) || gap(&paths[i])) {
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
struct Subsets<T> {
    choices: Vec<T>,
    table: Vec<(f64, usize)>,
    orientations: usize,
    full: usize,
}

impl<T: Copy> Subsets<T> {
    fn endings(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.table[self.full * self.choices.len()..]
            .iter()
            .enumerate()
            .filter_map(|(i, &(cost, _))| cost.is_finite().then_some((i, cost)))
    }

    fn trace(&self, mut i: usize, out: &mut [T]) {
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
    reversible: impl Fn(&Candidate) -> bool,
    from: Option<Point>,
    backwards: bool,
) -> Subsets<Candidate> {
    let n = paths.len();
    let orientations = if paths.iter().any(&reversible) { 2 } else { 1 };
    let mut choices = Vec::with_capacity(orientations * n);
    for &path in paths {
        choices.push(path);
        if orientations == 2 {
            let mut reversed = path;
            if reversible(&path) {
                reversed.reverse();
            }
            choices.push(reversed);
        }
    }
    let enter = |p: &Candidate| if backwards { p.end } else { p.start };
    let leave = |p: &Candidate| if backwards { p.start } else { p.end };
    directed(choices, orientations, required, from, enter, leave)
}

// Both individual paths and whole islands have directed entry and exit
// points. The state table needs only the distances between them.
fn directed<T>(
    choices: Vec<T>,
    orientations: usize,
    required: &[usize; EXACT_LIMIT],
    from: Option<Point>,
    enter: impl Fn(&T) -> Point,
    leave: impl Fn(&T) -> Point,
) -> Subsets<T> {
    let count = choices.len();
    let n = count / orientations;
    debug_assert!((1..=EXACT_LIMIT).contains(&n));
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
        |p| sparse(p) || gap(p),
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
    let search = subsets(window, &required, |_| !walls, neighbour, prefix);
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

// Use the same ownership rule for fixed-endpoint grouping and for the
// complete-island alternatives. A bridge may span separate contours.
fn fill_island(p: &Candidate, walls: &crate::WallPaths, tree: &WallNesting) -> Option<usize> {
    let i = tree.island(p.start, walls)?;
    (tree.island(p.end, walls)? == i).then_some(i)
}

/// Recover complete islands from the fixed-endpoint order. A hole and
/// all of its insets belong to the enclosing contour. A separate island
/// inside the hole still has its own root. Preserve the directed order
/// within each island, including all wall, bridge and solid dependencies.
pub(super) fn groups(
    order: &[Candidate],
    walls: &crate::WallPaths,
    tree: &WallNesting,
) -> Option<Vec<Vec<Candidate>>> {
    let n = tree.roots.len();
    if !(2..=EXACT_LIMIT).contains(&n) {
        return None;
    }
    let mut owner = vec![0; tree.nodes.len()];
    let mut groups = vec![vec![]; n];
    let mut stack = Vec::new();
    for (i, &root) in tree.roots.iter().enumerate() {
        stack.push(root);
        while let Some(w) = stack.pop() {
            owner[w] = i;
            stack.extend_from_slice(&tree.nodes[w].children);
        }
    }
    for &path in order {
        let island = match path.path {
            LocalPath::Wall { index, .. } => owner[index],
            // A thin wall can itself be a whole island without a loop.
            LocalPath::Line {
                fill: Fill::ThinWall,
                ..
            } => return None,
            LocalPath::Line { .. } | LocalPath::GapRun { .. } => fill_island(&path, walls, tree)?,
        };
        groups[island].push(path);
    }
    Some(groups)
}

/// Price each island as a directed group. Its internal cost is invariant
/// across permutations. Fix one entry at a time to recover the cheapest
/// traversal for every ordered pair of distinct first and last islands.
pub(super) fn tours<'a>(
    groups: &'a [Vec<Candidate>],
    mut emit: impl FnMut(Vec<&'a [Candidate]>, f64),
) {
    let n = groups.len();
    let slices: Vec<_> = groups.iter().map(Vec::as_slice).collect();
    let fixed = groups.iter().map(|g| travel_length(g)).sum::<f64>();
    for first in 0..n {
        let mut required = [1 << first; EXACT_LIMIT];
        required[first] = 0;
        let search = directed(
            slices.clone(),
            1,
            &required,
            None,
            |g| g[0].start,
            |g| g.last().unwrap().end,
        );
        for (last, links) in search.endings() {
            let mut visit = slices.clone();
            search.trace(last, &mut visit);
            emit(visit, fixed + links);
        }
    }
}

// FillConcentricInternal::reorder_by_shortest_traverse calls chain_points
// on the openings. The two endpoints of each point have identical XY, so
// ShortestPath.cpp's greedy segment merge reduces to joining free ends of
// distinct chains by increasing distance. Preserve each extrusion direction.
fn chain_points(paths: &[Candidate]) -> Vec<Candidate> {
    let n = paths.len();
    let mut links = Vec::with_capacity(n * (n - 1) / 2);
    for (a, path) in paths.iter().enumerate() {
        for (b, other) in paths[..a].iter().enumerate() {
            links.push((squared(path.start, other.start), b, a));
        }
    }
    links.sort_unstable();
    let mut mate: Vec<_> = (0..n).collect();
    let mut next = vec![[None, None]; n];
    let mut remaining = n - 1;
    for (_, a, b) in links {
        if mate[a] == b || next[a][1].is_some() || next[b][1].is_some() {
            continue;
        }
        let (left, right) = (mate[a], mate[b]);
        mate[left] = right;
        mate[right] = left;
        for (i, j) in [(a, b), (b, a)] {
            let slot = usize::from(next[i][0].is_some());
            next[i][slot] = Some(j);
        }
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    let mut order = Vec::with_capacity(n);
    let mut i = next.iter().position(|p| p[1].is_none()).unwrap();
    let mut prev = None;
    loop {
        order.push(paths[i]);
        let Some(j) = next[i].into_iter().flatten().find(|&j| Some(j) != prev) else {
            break;
        };
        prev = Some(i);
        i = j;
    }
    debug_assert_eq!(order.len(), n);
    order
}

pub(super) fn chain_openings(paths: &mut [Candidate], solids: &crate::SolidPaths) {
    let pass = |p: &Candidate| {
        let s = &solids.paths[p.solid_index()?];
        (!s.vertical && !s.widths_um.is_empty()).then_some(s.pass)
    };
    let mut i = 1;
    while i + 1 < paths.len() {
        let Some(id) = pass(&paths[i]) else {
            i += 1;
            continue;
        };
        let start = i;
        // Bound pair storage for very fragmented material, keeping both
        // neighbours of each run (and hence the visit endpoints) fixed.
        while i + 1 < paths.len() && pass(&paths[i]) == Some(id) && i - start < 256 {
            i += 1;
        }
        if i - start < 2 {
            continue;
        }
        let mut trial = chain_points(&paths[start..i]);
        let mut best = travel_length(&paths[start - 1..=i]);
        for _ in 0..2 {
            let cost = distance(paths[start - 1].end, trial[0].start)
                + travel_length(&trial)
                + distance(trial.last().unwrap().end, paths[i].start);
            if best - cost > 1e-6 {
                paths[start..i].copy_from_slice(&trial);
                best = cost;
            }
            trial.reverse();
        }
    }
}

// FillFloatingConcentric::toplogic_sort_extruisons only constrains paths
// within the same inset tree. Carry that independence into our directed
// visit search. No rotation or reversal of a clipped loop is legal here.
pub(super) fn order_solids(paths: &mut [Candidate], solids: &crate::SolidPaths) {
    let component = |p: &Candidate| solids.paths[p.solid_index()?].component;
    let mut i = 1;
    while i + 1 < paths.len() {
        // Keep both neighbours fixed, including a partially visible component
        // if the layer starts or finishes with solid fill.
        if component(&paths[i]).is_none() || component(&paths[i]) == component(&paths[i - 1]) {
            i += 1;
            continue;
        }
        let first = i;
        let mut choices = vec![];
        while i < paths.len() && choices.len() < 2 * EXACT_LIMIT {
            let Some(id) = component(&paths[i]) else {
                break;
            };
            let start = i;
            while i < paths.len() && component(&paths[i]) == Some(id) {
                i += 1;
            }
            if i == paths.len() {
                i = start;
                break;
            }
            let pass = solids.paths[paths[start].solid_index().unwrap()].pass;
            let reversible = paths[start..i].iter().all(|p| {
                let s = &solids.paths[p.solid_index().unwrap()];
                s.reversible() && s.pass == pass
            });
            choices.extend([(start, i, false), (start, i, reversible)]);
        }
        if choices.len() < 4 {
            i = i.max(first + 1);
            continue;
        }
        let enter = |&(a, b, back): &(usize, usize, bool)| {
            if back {
                paths[b - 1].end
            } else {
                paths[a].start
            }
        };
        let leave = |&(a, b, back): &(usize, usize, bool)| {
            if back {
                paths[a].start
            } else {
                paths[b - 1].end
            }
        };
        let mut order = choices.iter().step_by(2).copied().collect::<Vec<_>>();
        let mut best = 0.;
        let mut last = paths[first - 1].end;
        for block in &order {
            best += distance(last, enter(block));
            last = leave(block);
        }
        best += distance(last, paths[i].start);
        let search = directed(
            choices,
            2,
            &[0; EXACT_LIMIT],
            Some(paths[first - 1].end),
            enter,
            leave,
        );
        let mut which = None;
        for (end, links) in search.endings() {
            let cost = links + distance(leave(&search.choices[end]), paths[i].start);
            if best - cost > 1e-6 {
                best = cost;
                which = Some(end);
            }
        }
        if let Some(end) = which {
            search.trace(end, &mut order);
            let mut result = Vec::with_capacity(i - first);
            for (a, b, back) in order {
                let begin = result.len();
                result.extend_from_slice(&paths[a..b]);
                if back {
                    super::reverse_run(&mut result[begin..]);
                }
            }
            paths[first..i].copy_from_slice(&result);
        }
    }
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

// Studio chains gap fill with the island's other fill collections. Move
// whole chains only, retaining the relative order of every non-gap path
// and both visit endpoints. Never move a gap through a wall.
fn place_gaps(paths: &mut [Candidate]) {
    let mut first = 0;
    for end in 1..paths.len() {
        if end + 1 < paths.len()
            && matches!(paths[end].path, LocalPath::Line { fill, .. } if fill != Fill::ThinWall)
        {
            continue;
        }
        let span = &mut paths[first..=end];
        first = end;
        if !span[1..span.len() - 1].iter().any(gap) {
            continue;
        }
        if span.len() - 2 <= EXACT_LIMIT {
            // Fixed roles form an ordered subsequence. Only independent
            // gap paths may enter between them, in either direction.
            let mut required = [0; EXACT_LIMIT];
            let mut seen = 0;
            for (i, p) in span[1..span.len() - 1].iter().enumerate() {
                if !gap(p) {
                    required[i] = seen;
                    seen |= 1 << i;
                }
            }
            exact(span, &required);
            continue;
        }
        let mut trial = Vec::with_capacity(span.len());
        trial.push(span[0]);
        let middle = &span[1..span.len() - 1];
        trial.extend(middle.iter().filter(|p| !gap(p)).copied());
        trial.push(*span.last().unwrap());
        for mut p in middle.iter().copied().filter(gap) {
            let mut best = (f64::INFINITY, 0, false);
            for (j, [left, right]) in trial.array_windows().enumerate() {
                let (a, b) = (left.end, right.start);
                let forward = distance(a, p.start) + distance(p.end, b);
                let reverse = distance(a, p.end) + distance(p.start, b);
                let delta = forward.min(reverse) - distance(a, b);
                if delta < best.0 {
                    best = (delta, j + 1, reverse < forward);
                }
            }
            if best.2 {
                p.reverse();
            }
            trial.insert(best.1, p);
        }
        if travel_length(span) - travel_length(&trial) > 1e-6 {
            span.copy_from_slice(&trial);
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
    shorten_chains(paths);
    if tree.roots.is_empty() || input.walls.loops.len() < 2 {
        place_chains(paths, &input.solids);
        place_gaps(paths);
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
    place_gaps(paths);
    let mut best = travel_length(paths);
    for blocks in std::iter::once(nested).chain(grouped) {
        let mut route: Vec<_> = blocks.into_iter().flatten().collect();
        debug_assert_eq!(route.len(), paths.len());
        shorten_chains(&mut route);
        place_chains(&mut route, &input.solids);
        place_gaps(&mut route);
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
        let i = fill_island(&p, walls, tree)?;
        if sparse(&p) || gap(&p) {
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
            fixed_gap: false,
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
    fn attached_top_residuals_are_fixed_even_next_to_free_perimeter_gaps() {
        let mut fixed = line(Fill::Gap, 1, [5000, 5000], [7000, 5000]);
        fixed.fixed_gap = true;
        let mut paths = [
            line(Fill::Top, 0, [0, 0], [1000, 0]),
            fixed,
            line(Fill::Gap, 0, [7200, 5200], [100, 100]),
            line(Fill::Top, 1, [1000, 400], [0, 400]),
            line(Fill::Top, 2, [0, 800], [1000, 800]),
        ];
        shorten_chains(&mut paths);
        place_gaps(&mut paths);
        let after: Vec<_> = paths.iter().filter(|p| !gap(p)).map(|p| p.path).collect();
        assert_eq!(after[1], fixed.path);
        assert_eq!(after.len(), 4);
    }

    #[test]
    fn island_orders_keep_holes_with_their_contour_and_reject_uncertain_ownership() {
        use crate::{Wall, WallPaths, nesting::NestWalls};
        use pipeline::Stage;

        let square = |a, b, hole| {
            let mut points = vec![[a, a], [b, a], [b, b], [a, b]];
            if hole {
                points.reverse();
            }
            Wall {
                depth: 0,
                width_um: 420,
                points,
            }
        };
        let walls = WallPaths {
            loops: vec![
                square(0, 40000, false),
                square(5000, 35000, true),
                square(10000, 30000, false),
            ],
        };
        let tree = NestWalls.run(&walls).unwrap();
        let wall = |index: usize| Candidate {
            fixed_gap: false,
            path: LocalPath::Wall { index, seam: 0 },
            start: walls.loops[index].points[0],
            end: walls.loops[index].points[0],
        };
        let mut order = [
            wall(1),
            wall(2),
            wall(0),
            line(Fill::Bottom, 0, [1000, 1000], [3000, 3000]),
            line(Fill::Bridge, 0, [12000, 12000], [28000, 12000]),
            line(Fill::Gap, 0, [2000, 2000], [3000, 2000]),
        ];
        let grouped = groups(&order, &walls, &tree).unwrap();
        for (group, indices) in grouped.iter().zip([vec![1, 4], vec![0, 2, 3, 5]]) {
            assert!(
                group
                    .iter()
                    .map(|p| p.path)
                    .eq(indices.iter().map(|&i| order[i].path))
            );
        }
        // A bridge to another island, a point in the void and an isolated
        // thin feature cannot use a complete island permutation.
        for path in [
            line(Fill::Bridge, 0, [1000, 1000], [12000, 12000]),
            line(Fill::Bridge, 0, [6000, 6000], [8000, 8000]),
            line(Fill::ThinWall, 0, [2000, 1000], [3000, 1000]),
        ] {
            order[4] = path;
            assert!(groups(&order, &walls, &tree).is_none());
        }
        assert!(groups(&order, &walls, &WallNesting::default()).is_none());
    }

    #[test]
    fn directed_island_prices_match_every_first_and_last_pair_by_exhaustion() {
        let groups: Vec<_> = [(12, 3), (0, 45), (29, 19), (52, -1), (-3, 22)]
            .into_iter()
            .enumerate()
            .map(|(i, (x, y))| {
                vec![
                    line(Fill::Top, i, [x, y], [x + 2, y + 1]),
                    line(Fill::Top, i + 5, [x + 3, y], [x + 4, y - 5]),
                ]
            })
            .collect();
        fn enumerate(groups: &mut [&[Candidate]], at: usize, prices: &mut [[f64; 5]; 5]) {
            if at == groups.len() {
                let all: Vec<_> = groups.iter().flat_map(|g| g.iter().copied()).collect();
                let id = |g: &[Candidate]| match g[0].path {
                    LocalPath::Line { index, .. } => index,
                    _ => unreachable!(),
                };
                let price = &mut prices[id(groups[0])][id(groups[4])];
                *price = price.min(travel_length(&all));
                return;
            }
            for i in at..groups.len() {
                groups.swap(at, i);
                enumerate(groups, at + 1, prices);
                groups.swap(at, i);
            }
        }
        let mut prices = [[f64::INFINITY; 5]; 5];
        let mut slices: Vec<_> = groups.iter().map(Vec::as_slice).collect();
        enumerate(&mut slices, 0, &mut prices);
        let mut count = 0;
        tours(&groups, |visit, price| {
            let id = |v: &[Candidate]| slices.iter().position(|g| g[0].path == v[0].path).unwrap();
            let optimum = &mut prices[id(visit[0])][id(visit[4])];
            assert!((*optimum - price).abs() < 1e-6);
            *optimum = f64::INFINITY;
            let paths: Vec<_> = visit.iter().flat_map(|g| g.iter().copied()).collect();
            assert!((travel_length(&paths) - price).abs() < 1e-6);
            count += 1;
        });
        assert_eq!(count, 20);
    }

    #[test]
    fn gap_routing_can_interleave_whole_tracks_without_crossing_walls_or_reversing_rasters() {
        let wall = Candidate {
            fixed_gap: false,
            path: LocalPath::Wall { index: 0, seam: 0 },
            start: [0, 0],
            end: [0, 0],
        };
        let mut paths = [
            line(Fill::Gap, 0, [-10, 0], [-1, 0]),
            wall,
            line(Fill::Gap, 1, [200, 0], [100, 0]),
            line(Fill::Bottom, 0, [1, 0], [99, 0]),
            line(Fill::Bottom, 1, [201, 0], [300, 0]),
            line(Fill::Top, 0, [301, 0], [310, 0]),
        ];
        let before = paths;
        place_gaps(&mut paths);
        for (i, j) in [(0, 0), (1, 1), (2, 3), (4, 4), (5, 5)] {
            assert_eq!(paths[i].path, before[j].path);
        }
        assert_eq!(
            paths[3].path,
            LocalPath::Line {
                fill: Fill::Gap,
                index: 1,
                reverse: true
            }
        );
        assert!(travel_length(&paths) < travel_length(&before));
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
        shorten_chains(&mut paths);
        assert!((travel_length(&paths) - optimum).abs() < 1e-6);
        assert_eq!(paths[0].path, original[0].path);
        assert_eq!(paths[6].path, original[6].path);
        let routed = paths.map(|p| p.path);
        shorten_chains(&mut paths);
        assert_eq!(paths.map(|p| p.path), routed);
    }

    #[test]
    fn internal_openings_chain_only_inside_an_independent_pass() {
        let paths = [
            line(Fill::Bottom, 0, [-10, 0], [0, 0]),
            line(Fill::Solid, 0, [100, 0], [101, 0]),
            line(Fill::Solid, 1, [300, 0], [301, 0]),
            line(Fill::Solid, 2, [200, 0], [201, 0]),
            line(Fill::Solid, 3, [400, 0], [401, 0]),
            line(Fill::Top, 0, [500, 0], [510, 0]),
        ];
        let mut solids = crate::SolidPaths {
            paths: paths[1..5]
                .iter()
                .map(|p| crate::SolidPath {
                    points: vec![p.start, p.end],
                    width_um: 420,
                    widths_um: vec![420],
                    pass: 0,
                    component: Some(0),
                    vertical: false,
                    monotonic: false,
                    from_loop: true,
                    floating: vec![false],
                })
                .collect(),
            ..Default::default()
        };
        let mut reordered = paths;
        chain_openings(&mut reordered, &solids);
        assert!(travel_length(&reordered) < travel_length(&paths));
        assert_eq!(
            reordered.map(|p| p.path),
            [0, 1, 3, 2, 4, 5].map(|i| paths[i].path)
        );
        for s in &mut solids.paths {
            s.vertical = true;
        }
        let mut pinned = paths;
        chain_openings(&mut pinned, &solids);
        assert_eq!(pinned.map(|p| p.path), paths.map(|p| p.path));
        for (i, s) in solids.paths.iter_mut().enumerate() {
            s.vertical = false;
            s.pass = i / 2;
        }
        chain_openings(&mut pinned, &solids);
        assert_eq!(pinned.map(|p| p.path), paths.map(|p| p.path));
    }

    #[test]
    fn disjoint_solids_can_trade_places_without_reversing_loops_or_crossing_passes() {
        let mut paths = [
            line(Fill::Top, 0, [0, 1], [0, 0]),
            line(Fill::Solid, 0, [9000, 0], [9100, 0]),
            line(Fill::Solid, 1, [9300, 0], [9400, 0]),
            line(Fill::Solid, 2, [3000, 0], [1000, 0]),
            line(Fill::Sparse, 0, [10000, 0], [11000, 0]),
        ];
        let before = paths;
        let mut solids = crate::SolidPaths::default();
        for (i, p) in paths[1..4].iter().enumerate() {
            solids.paths.push(crate::SolidPath {
                points: vec![p.start, p.end],
                width_um: 420,
                widths_um: vec![],
                pass: i,
                component: Some(usize::from(i == 2)),
                vertical: false,
                monotonic: false,
                from_loop: i == 0,
                floating: vec![false],
            });
        }
        order_solids(&mut paths, &solids);
        assert!(travel_length(&paths) < travel_length(&before));
        let mut first = before[3];
        first.reverse();
        assert_eq!(
            paths.map(|p| p.path),
            [before[0], first, before[1], before[2], before[4]].map(|p| p.path)
        );
        // Even a cheaper route must not take just one path out of a
        // component if its neighbour is pinned at a layer endpoint.
        let mut fixed = before;
        order_solids(&mut fixed[1..], &solids);
        assert_eq!(fixed.map(|p| p.path), before.map(|p| p.path));
    }

    #[test]
    fn sparse_insertion_respects_the_wall_and_the_complete_solid_pass() {
        let mut paths = [
            line(Fill::Top, 0, [0, 1], [0, 0]),
            Candidate {
                fixed_gap: false,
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
                    component: None,
                    widths_um: Vec::new(),
                    points: vec![p.start, p.end],
                    width_um: 420,
                    pass: 0,
                    vertical: true,
                    monotonic: false,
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
