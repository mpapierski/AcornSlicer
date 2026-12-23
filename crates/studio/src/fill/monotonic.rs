// SPDX-License-Identifier: AGPL-3.0-only
//! Lines drawn from left to right only: the monotonic regions of Bambu Studio v02.09.02.62,
//! src/libslic3r/Fill/FillRectilinear.cpp (Prusa Research, Bambu Lab and contributors), and
//! the ant colony that orders them. Its random numbers start from the same seed each time.
use super::rectilinear::is_dot;
use super::scan::{self, Column, Kind, LEFT, Outlines, Quality, RIGHT, Way};
use crate::random::Mt19937;
use clipper6::{EPSILON, Point, Polyline, Polylines, SCALED_EPSILON, SCALING_FACTOR};
use std::collections::BTreeMap;

/// Part of a column from its lowest to its highest inner crossing.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    low: usize,
    high: usize,
}

/// Successive columns that overlap no others, which one zig-zag fills.
#[derive(Clone, Debug)]
struct Region {
    /// Column and run on each side.
    left: (usize, Run),
    right: (usize, Run),
    /// Length of the zig-zag from the lower and from the upper left end, less the shorter one.
    lengths: [f32; 2],
    /// Whether the zig-zag from the lower left end leaves at the upper right one.
    flips: bool,
    /// Regions to draw before and after this one.
    before: Vec<usize>,
    after: Vec<usize>,
}

impl Region {
    fn start(&self, flipped: bool) -> usize {
        if flipped { self.left.1.high } else { self.left.1.low }
    }

    fn end(&self, flipped: bool) -> usize {
        if flipped == self.flips { self.right.1.low } else { self.right.1.high }
    }

    fn length(&self, flipped: bool) -> f32 {
        self.lengths[usize::from(flipped)]
    }
}

/// `vertical_run_bottom()`: down the column, past outer crossings along the outline.
fn bottom(column: &Column, mut i: usize) -> usize {
    let crossings = &column.crossings;
    loop {
        while crossings[i].kind != Kind::InnerLow {
            i -= 1;
        }
        if crossings[i - 1].kind == Kind::InnerHigh {
            i -= 1;
        } else if let Some(down) = crossings[i].valid_along(Way::Down) {
            i = down;
        } else {
            return i;
        }
    }
}

/// `vertical_run_top()`.
fn top(column: &Column, mut i: usize) -> usize {
    let crossings = &column.crossings;
    loop {
        while crossings[i].kind != Kind::InnerHigh {
            i += 1;
        }
        if crossings[i + 1].kind == Kind::InnerLow {
            i += 1;
        } else if let Some(up) = crossings[i].valid_along(Way::Up) {
            i = up;
        } else {
            return i;
        }
    }
}

/// `end_of_vertical_run()`: like `top()` for a start at the bottom of a run.
fn end_of_run(column: &Column, start: usize) -> usize {
    let crossings = &column.crossings;
    let raw = |start: usize| {
        let after = &crossings[start + 1..];
        let outer = after.iter().position(|c| c.kind == Kind::OuterHigh);
        let outer = start + 1 + outer.expect("a column ends at the outer outline");
        if crossings[outer - 1].is_inner() { outer - 1 } else { outer }
    };
    let mut end = raw(start);
    while let Some(up) = crossings[end].valid_along(Way::Up) {
        end = raw(up);
    }
    end
}

/// `overlap_bottom()` and `overlap_top()`: the run of the column on the given side that the
/// outline of this run leads to.
fn overlap(run: Run, this: &Column, other: &Column, side: usize) -> Option<Run> {
    let crossings = &this.crossings;
    let mut i = run.low;
    let low = loop {
        if crossings[i].is_inner() {
            if let Some(to) = crossings[i].across(side) {
                break to;
            }
            if i == run.high {
                return None;
            }
        }
        if crossings[i].kind != Kind::InnerHigh || crossings[i + 1].kind == Kind::InnerLow {
            i += 1;
        } else {
            i = crossings[i].valid_along(Way::Up)?;
        }
    };
    let mut i = run.high;
    let high = loop {
        if crossings[i].is_inner() {
            if let Some(to) = crossings[i].across(side) {
                break to;
            }
            if i == run.low {
                return None;
            }
        }
        if crossings[i].kind != Kind::InnerLow || crossings[i - 1].kind == Kind::InnerHigh {
            i -= 1;
        } else {
            i = crossings[i].valid_along(Way::Down)?;
        }
    };
    Some(Run { low: bottom(other, low), high: top(other, high) })
}

/// `generate_montonous_regions()`.
fn regions(columns: &mut [Column]) -> Vec<Region> {
    let mut out = Vec::new();
    for seed in 0..columns.len() {
        let mut i = 1;
        while i + 1 < columns[seed].crossings.len() {
            let rest = &columns[seed].crossings[i..];
            let Some(low) = rest.iter().position(|c| c.kind == Kind::InnerLow) else { break };
            let low = i + low;
            let run = Run { low, high: end_of_run(&columns[seed], low) };
            i = run.high + 1;
            if columns[seed].crossings[low].used_up {
                continue;
            }
            columns[seed].crossings[low].used_up = true;
            let left = (seed, run);
            let mut right = left;
            for next in seed + 1..columns.len() {
                let [this, other] = [&columns[next - 1], &columns[next]];
                let Some(run) = overlap(right.1, this, other, RIGHT) else { break };
                // Each of the two runs has to overlap no other one.
                if top(other, run.low) != run.high
                    || overlap(run, other, this, LEFT) != Some(right.1)
                {
                    break;
                }
                columns[next].crossings[run.low].used_up = true;
                right = (next, run);
            }
            let flips = (right.0 - left.0) % 2 == 0;
            let lengths = [0.; 2];
            out.push(Region { left, right, lengths, flips, before: vec![], after: vec![] });
        }
    }
    out
}

/// One column of a zig-zag: the crossing where it ends and the one that the next column
/// starts at. `trace` gets every stretch between inner crossings.
fn climb(columns: &[Column], c: usize, start: usize, mut trace: impl FnMut(usize, Option<usize>)) -> (usize, Option<usize>) {
    let crossings = &columns[c].crossings;
    let up = crossings[start].is_low();
    let mut i = start;
    let mut right = crossings[i].across(RIGHT);
    loop {
        loop {
            if up {
                i += 1;
                right = right.max(crossings[i].across(RIGHT));
                if [i, i + 1].map(|i| crossings[i].kind) == [Kind::InnerHigh, Kind::OuterHigh] {
                    break;
                }
            } else {
                i -= 1;
                right = crossings[i].across(RIGHT).or(right);
                if [i, i - 1].map(|i| crossings[i].kind) == [Kind::InnerLow, Kind::OuterLow] {
                    break;
                }
            }
        }
        let next = crossings[i].valid_along(if up { Way::Up } else { Way::Down });
        trace(i, next);
        match next {
            Some(next) => i = next,
            None => return (i, right),
        }
    }
}

/// Where the zig-zag enters the column after `c`, and whether along the outline.
fn enter(columns: &[Column], c: usize, end: usize, right: Option<usize>) -> (usize, bool) {
    let right = right.expect("the runs of a region overlap");
    let next = &columns[c + 1];
    let crossing = &columns[c].crossings[end];
    // The columns alternate, so one that ends at the top goes on from the top.
    let to = if crossing.is_low() { bottom(next, right) } else { top(next, right) };
    let along = crossing.across(RIGHT) == Some(to)
        && crossing.links[RIGHT].quality == Quality::Valid;
    (to, along)
}

fn norm(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

fn outer(i: usize, low: bool) -> usize {
    if low { i - 1 } else { i + 1 }
}

/// `montonous_region_path_length()`: the ways between the columns, in millimetres.
fn length(region: &Region, flipped: bool, outlines: &Outlines, columns: &[Column]) -> f32 {
    let mut start = region.start(flipped);
    let mut total = 0_f32;
    let mut last: Option<Point> = None;
    for c in region.left.0..=region.right.0 {
        let column = &columns[c];
        if let Some(last) = last.take() {
            let first = outer(start, column.crossings[start].is_low());
            let first = column.point(first);
            // The coordinates are cast before they are subtracted.
            total += norm(last.x as f32 - first.x as f32, last.y as f32 - first.y as f32);
        }
        let (end, right) = climb(columns, c, start, |_, _| ());
        if c == region.right.0 {
            break;
        }
        let (to, along) = enter(columns, c, end, right);
        if along {
            let length = outlines.length_across(columns, c, end, to) as f32;
            total = length.mul_add(0.5, total);
        } else {
            last = Some(column.point(outer(end, column.crossings[end].is_low())));
        }
        start = to;
    }
    total * SCALING_FACTOR as f32
}

/// `connect_monotonic_regions()`: which regions overlap on neighbouring columns.
fn connect(regions: &mut [Region], outlines: &Outlines, columns: &[Column]) {
    let ends = |side: fn(&Region) -> (usize, Run)| -> BTreeMap<(usize, usize), usize> {
        let end = |(i, r): (usize, &Region)| ((side(r).0, side(r).1.low), i);
        regions.iter().enumerate().map(end).collect()
    };
    let (starts, stops) = (ends(|r| r.left), ends(|r| r.right));
    let mut links = Vec::new();
    // Every run between the two ends of the overlap.
    let runs = |column: usize, overlap: Run| {
        let mut low = Some(overlap.low);
        std::iter::from_fn(move || {
            let this = low?;
            let high = top(&columns[column], this);
            let after = &columns[column].crossings[high..];
            low = (high != overlap.high)
                .then(|| after.iter().position(|c| c.kind == Kind::InnerLow))
                .flatten()
                .map(|i| high + i);
            Some((column, this))
        })
    };
    for (i, region) in regions.iter().enumerate() {
        let (c, run) = region.left;
        if c > 0
            && let Some(left) = overlap(run, &columns[c], &columns[c - 1], LEFT)
        {
            links.extend(runs(c - 1, left).filter_map(|end| Some((*stops.get(&end)?, i, true))));
        }
        let (c, run) = region.right;
        if c + 1 < columns.len()
            && let Some(right) = overlap(run, &columns[c], &columns[c + 1], RIGHT)
        {
            let found = runs(c + 1, right).map_while(|start| starts.get(&start));
            links.extend(found.map(|&to| (i, to, false)));
        }
    }
    for (from, to, after) in links {
        if after {
            regions[from].after.push(to);
        } else {
            regions[to].before.push(from);
        }
    }
    for region in &mut *regions {
        region.before.sort_unstable();
        region.after.sort_unstable();
    }
    // One side may see an overlap that the other does not.
    let insert = |list: &mut Vec<usize>, i: usize| {
        if let Err(at) = list.binary_search(&i) {
            list.insert(at, i);
        }
    };
    for i in 0..regions.len() {
        for from in regions[i].before.clone() {
            insert(&mut regions[from].after, i);
        }
        for to in regions[i].after.clone() {
            insert(&mut regions[to].before, i);
        }
    }
    for region in regions {
        let [a, b] = [false, true].map(|flipped| length(region, flipped, outlines, columns));
        region.lengths = if a > b { [a - b, 0.] } else { [0., b - a] };
    }
}

/// `AntPath`: the way from the end of one region to the start of another.
#[derive(Clone, Copy, Debug)]
struct Passage {
    /// Millimetres; negative until it is needed.
    length: f32,
    visibility: f32,
    pheromone: f32,
}

/// `AntPathMatrix`. Studio meant to measure neighbours along the outline, but its condition
/// never holds, so all ways are straight.
struct Ways<'a> {
    regions: &'a [Region],
    columns: &'a [Column],
    ways: Vec<Passage>,
}

impl Ways<'_> {
    fn index(&mut self, (from, flipped_from): (usize, bool), (to, flipped_to): (usize, bool)) -> usize {
        let row = 2 * from + usize::from(flipped_from);
        let i = row * self.regions.len() * 2 + 2 * to + usize::from(flipped_to);
        if self.ways[i].length == -1. {
            let (a, b) = (&self.regions[from], &self.regions[to]);
            let end = self.columns[a.right.0].point(a.end(flipped_from));
            let start = self.columns[b.left.0].point(b.start(flipped_to));
            let length = norm((start.x - end.x) as f32, (start.y - end.y) as f32);
            let length = length * SCALING_FACTOR as f32;
            self.ways[i].length = length;
            self.ways[i].visibility = 1. / (length + EPSILON as f32);
        }
        i
    }

    fn get(&mut self, from: (usize, bool), to: (usize, bool)) -> Passage {
        let i = self.index(from, to);
        self.ways[i]
    }
}

/// What an ant can do next.
#[derive(Clone, Copy)]
struct Candidate {
    to: (usize, bool),
    way: usize,
    probability: f32,
}

/// `chain_monotonic_regions()`: regions in order, and whether each is flipped.
fn chain(regions: &[Region], columns: &[Column]) -> Vec<(usize, bool)> {
    const ROUNDS: usize = 25;
    const ROUNDS_WITHOUT_CHANGE: usize = 8;
    const EVAPORATION: f32 = 0.1;
    const DIVERSIFICATION: f32 = 0.1;
    const TAKE_BEST: f32 = 0.9;
    let mut random = Mt19937::default();
    let first: Vec<_> = (0..regions.len()).filter(|&i| regions[i].before.is_empty()).collect();
    // One more than the regions that have to be drawn before, and zero once it is drawn.
    let waiting: Vec<_> = regions.iter().map(|r| 1 + r.before.len()).collect();
    let unknown = Passage { length: -1., visibility: -1., pheromone: 0.5 };
    let count = regions.len() * regions.len() * 4;
    let mut ways = Ways { regions, columns, ways: vec![unknown; count] };
    let take = |queue: &mut Vec<usize>, region: usize| {
        let i = queue.iter().position(|&i| i == region).expect("the region is in the queue");
        queue.swap_remove(i);
    };

    // A greedy path gives the scale of the pheromones.
    let initial = {
        let mut queue = first.clone();
        let mut waiting = waiting.clone();
        let mut end = (queue.pop().expect("some region is the first"), false);
        waiting[end.0] = 0;
        let mut total = regions[end.0].length(false);
        while !queue.is_empty() || !regions[end.0].after.is_empty() {
            let after = &regions[end.0].after;
            let mut nearest = |among: &mut dyn Iterator<Item = usize>| {
                let mut best = (0., None);
                for next in among {
                    for flipped in [false, true] {
                        let visibility = ways.get(end, (next, flipped)).visibility;
                        if visibility > best.0 {
                            best = (visibility, Some((next, flipped)));
                        }
                    }
                }
                best.1
            };
            let ready = nearest(&mut after.iter().copied().filter(|&i| waiting[i] == 2));
            let next = ready.or_else(|| nearest(&mut queue.iter().copied()));
            let next = next.expect("the regions have an order");
            for &other in after {
                waiting[other] -= 1;
                if waiting[other] == 1 && other != next.0 {
                    queue.push(other);
                }
            }
            if ready.is_none() {
                take(&mut queue, next.0);
            }
            total += regions[next.0].length(next.1) + ways.get(end, next).length;
            end = next;
            waiting[next.0] = 0;
        }
        0.1 / total
    };
    ways.ways.iter_mut().for_each(|way| way.pheromone = initial);

    let mut best = Vec::new();
    let mut best_length = f32::MAX;
    let mut unchanged = 0;
    // Regions with the ways to the next ones. Studio swaps it with the best path, so what is
    // left here after a round may be an earlier one.
    let mut path: Vec<((usize, bool), usize)> = Vec::new();
    for _ in 0..ROUNDS {
        if unchanged == ROUNDS_WITHOUT_CHANGE {
            break;
        }
        let mut improved = false;
        for _ in 0..regions.len().min(10) {
            path.clear();
            let mut queue = first.clone();
            let mut waiting = waiting.clone();
            let start = random.below(queue.len() as u32) as usize;
            let start = (queue[start], random.next() > u64::MAX / 2);
            take(&mut queue, start.0);
            waiting[start.0] = 0;
            path.push((start, usize::MAX));
            loop {
                let at = path[path.len() - 1].0;
                let after = &regions[at.0].after;
                if queue.is_empty() && after.is_empty() {
                    break;
                }
                let mut ready = Vec::with_capacity(after.len());
                for &next in after {
                    waiting[next] -= 1;
                    if waiting[next] == 1 {
                        ready.push(next);
                    }
                }
                let direct = 2 * ready.len();
                let next = if ready.is_empty() { &queue } else { &ready };
                let candidates: Vec<_> = next
                    .iter()
                    .flat_map(|&next| [(next, false), (next, true)])
                    .map(|to| {
                        let way = ways.index(at, to);
                        let Passage { pheromone, visibility, .. } = ways.ways[way];
                        let probability = pheromone * (visibility * visibility);
                        Candidate { to, way, probability }
                    })
                    .collect();
                let dice = random.next() as f32 / u64::MAX as f32;
                let taken = if dice < TAKE_BEST {
                    let better = |best: usize, i: usize| {
                        if candidates[best].probability < candidates[i].probability { i } else { best }
                    };
                    (0..candidates.len()).reduce(better).expect("the regions have an order")
                } else {
                    let total = candidates.iter().fold(0., |sum, c| sum + c.probability);
                    let mut threshold = random.next() as f32 * total / u64::MAX as f32;
                    let reached = candidates.iter().position(|c| {
                        threshold -= c.probability;
                        threshold <= 0.
                    });
                    reached.unwrap_or(candidates.len() - 1)
                };
                let Candidate { to, way, .. } = candidates[taken];
                for candidate in &candidates[..direct] {
                    let region = candidate.to.0;
                    if queue.last() != Some(&region) && region != to.0 {
                        queue.push(region);
                    }
                }
                if taken >= direct {
                    take(&mut queue, to.0);
                }
                path.last_mut().expect("the path has a start").1 = way;
                path.push((to, usize::MAX));
                waiting[to.0] = 0;
                let pheromone = &mut ways.ways[way].pheromone;
                *pheromone = (1. - DIVERSIFICATION).mul_add(*pheromone, DIVERSIFICATION * initial);
            }
            let last = path[path.len() - 1].0;
            let mut length = regions[last.0].length(last.1);
            for pair in path.windows(2) {
                let [(from, _), (to, _)] = pair else { unreachable!() };
                length = length + regions[from.0].length(from.1) + ways.get(*from, *to).length;
            }
            if length < best_length {
                best_length = length;
                std::mem::swap(&mut best, &mut path);
                if length == 0. {
                    return best.into_iter().map(|(region, _)| region).collect();
                }
                improved = true;
            }
        }
        let cost = best_length + EPSILON as f32;
        for &(_, way) in path.iter().rev().skip(1) {
            let pheromone = &mut ways.ways[way].pheromone;
            *pheromone = (1. - EVAPORATION).mul_add(*pheromone, EVAPORATION / cost);
        }
        unchanged = if improved { 0 } else { unchanged + 1 };
    }
    best.into_iter().map(|(region, _)| region).collect()
}

/// `polylines_from_paths()`. The first line can go on from the last one that is there already.
fn draw(path: &[(usize, bool)], regions: &[Region], outlines: &Outlines, columns: &[Column], out: &mut Polylines) {
    let mut open = false;
    // Ends the last line at the outer outline of `column`.
    let finish = |out: &mut Polylines, c: usize, end: usize| {
        let mut line: Polyline = out.pop().expect("a line is open");
        let column = &columns[c];
        let last = line.points.len() - 1;
        line.points[last] = column.point(outer(end, column.crossings[end].is_low()));
        if is_dot(&mut line) {
            return;
        }
        // Lines that only a phony crossing separates.
        if let Some(previous) = out.last_mut() {
            let end = previous.points.len() - 1;
            let (a, b) = (line.points[0], previous.points[end]);
            if [a.x - b.x, a.y - b.y].iter().all(|d| f64::from(d.abs()) < SCALED_EPSILON) {
                previous.points[end] = Point { x: (b.x + a.x) / 2, y: (b.y + a.y) / 2 };
                previous.points.extend_from_slice(&line.points[1..]);
                return;
            }
        }
        out.push(line);
    };
    for (n, &(region, flipped)) in path.iter().enumerate() {
        let region = &regions[region];
        let mut start = region.start(flipped);
        if n > 0 {
            let (previous, flipped) = path[n - 1];
            let previous = &regions[previous];
            let (c, end) = (previous.right.0, previous.end(flipped));
            let crossing = &columns[c].crossings[end];
            let along = c + 1 == region.left.0
                && crossing.across(RIGHT) == Some(start)
                && crossing.links[RIGHT].quality == Quality::Valid;
            if along {
                let line = out.last_mut().expect("a line is open");
                outlines.trace_across(&mut line.points, columns, [c, end, start], RIGHT);
            } else {
                finish(out, c, end);
                open = false;
            }
        }
        for c in region.left.0..=region.right.0 {
            let column = &columns[c];
            let low = column.crossings[start].is_low();
            if open {
                let line = out.last_mut().expect("a line is open");
                line.points.push(column.point(start));
            } else {
                out.push(vec![column.point(outer(start, low))].into());
                open = true;
            }
            let line = out.len() - 1;
            let (end, right) = climb(columns, c, start, |i, next| {
                out[line].points.push(column.point(i));
                if let Some(next) = next {
                    let from = &column.crossings[i];
                    // The contour is followed forwards from the left link of the upper end.
                    let (side, way) = if low { (LEFT, Way::Up) } else { (RIGHT, Way::Down) };
                    let forward = from.links[side].way == way;
                    let to = &column.crossings[next];
                    outlines.trace(&mut out[line].points, from, to, column.x, forward);
                }
            });
            if c == region.right.0 {
                break;
            }
            let (to, along) = enter(columns, c, end, right);
            if along {
                outlines.trace_across(&mut out[line].points, columns, [c, end, to], RIGHT);
            } else {
                finish(out, c, end);
                open = false;
            }
            start = to;
        }
    }
    if let Some(&(region, flipped)) = path.last() {
        let region = &regions[region];
        finish(out, region.right.0, region.end(flipped));
    }
}

/// The part of `fill_surface_by_lines()` for monotonic infill. Adds the lines to those of
/// other areas.
pub fn sweep(outlines: &Outlines, columns: &mut [Column], out: &mut Polylines) {
    scan::split_pinched(columns);
    let mut regions = regions(columns);
    if regions.is_empty() {
        return;
    }
    connect(&mut regions, outlines, columns);
    let path = chain(&regions, columns);
    draw(&path, &regions, outlines, columns, out);
}
