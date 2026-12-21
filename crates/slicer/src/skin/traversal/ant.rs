// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear.cpp, AntPathMatrix,
//! connect_monotonic_regions and chain_monotonic_regions (Bambu Lab,
//! Prusa Research and contributors). Costs are relative to the cheaper
//! traversal of each region. Only the order and initial side are chosen.
use super::Region;
use crate::{Point, Segment};

// Studio accumulates costs in 10 nm units, then uses unscale<float>.
// Applying the conversion before summing can reverse a near-tied route.
const UNITS_PER_UM: f32 = crate::geometry::FinePolygons::UNITS_PER_UM as f32;
const MM_PER_UNIT: f32 = 1. / (1000. * UNITS_PER_UM);

fn distance(a: Point, b: Point, along: usize) -> f32 {
    // AntPathMatrix subtracts integer inner crossings before Vec2f::norm.
    // Use differences for outer tips too: casting absolute positions first
    // can change a region's order when a large input mesh is translated.
    let [x, y] = [1 - along, along].map(|i| a[i].abs_diff(b[i]) as f32 * UNITS_PER_UM);
    x.mul_add(x, y * y).sqrt()
}

struct Visit {
    entry: Point,
    exit: Point,
    extra: f32,
}

// The high end in scan space is the lower object coordinate, on either
// scan axis. Alternate the direction at every step inside a region.
fn reverse([a, b]: Segment, along: usize, high: bool, step: usize) -> bool {
    (a[along] > b[along]) ^ !step.is_multiple_of(2) ^ !high
}

impl Visit {
    fn new(
        rows: &[Segment],
        crossings: &[Segment],
        region: &Region,
        along: usize,
        high: bool,
        turn: &impl Fn(usize, bool, usize, bool) -> Option<f32>,
    ) -> Self {
        let backward = |i: usize| reverse(rows[region.rows[i]], along, high, i);
        // Price existing contour turns at half their length and use
        // full outer-to-outer distances for non-extruding links.
        let mut extra = 0.;
        for (i, &[a, b]) in region.rows.array_windows().enumerate() {
            let (back, next) = (backward(i), backward(i + 1));
            let from = rows[a][usize::from(!back)];
            let to = rows[b][usize::from(next)];
            extra += turn(a, back, b, next).map_or_else(
                || distance(from, to, along),
                |length| 0.5 * (length * UNITS_PER_UM),
            );
        }
        let j = region.rows.len() - 1;
        Self {
            entry: crossings[region.rows[0]][usize::from(backward(0))],
            exit: crossings[region.rows[j]][usize::from(!backward(j))],
            extra: extra * MM_PER_UNIT,
        }
    }
}

#[derive(Clone, Copy)]
struct Link {
    length: f32,
    visibility: f32,
    pheromone: f32,
}
const EPSILON: f32 = 1e-4; // mm, libslic3r.h
const EVAPORATION: f32 = 0.1;
const TAKE_BEST: f32 = 0.9;

struct Search<'a> {
    regions: &'a [Region],
    visits: Vec<Visit>,
    links: Vec<Link>,
    starts: Vec<usize>,
    initial: f32,
    queue: Vec<usize>,
    waiting: Vec<usize>,
    weights: Vec<f32>,
}

fn draw(n: usize, random: &mut impl FnMut() -> u64) -> usize {
    if n == 1 {
        return 0;
    }
    // libc++ uniform_int_distribution on a full-width engine.
    let mask = n.next_power_of_two() - 1;
    loop {
        let i = random() as usize & mask;
        if i < n {
            return i;
        }
    }
}

impl Search<'_> {
    fn trace(
        &mut self,
        random: &mut impl FnMut() -> u64,
        route: &mut Vec<usize>,
        greedy: bool,
    ) -> f32 {
        route.clear();
        self.waiting.clear();
        self.waiting.extend(self.regions.iter().map(|r| r.waiting));
        self.queue.clone_from(&self.starts);
        let first = if greedy {
            2 * self.queue.pop().unwrap()
        } else {
            let i = draw(self.queue.len(), random);
            2 * self.queue.swap_remove(i) + usize::from(random() > u64::MAX / 2)
        };
        route.push(first);
        let mut cost = self.visits[first].extra;
        while route.len() < self.regions.len() {
            let from = *route.last().unwrap();
            let slot = self.queue.len();
            // The scan's low end has the larger object coordinate. New
            // successors take precedence over older, already ready regions.
            for &id in self.regions[from / 2].unlock.iter().rev() {
                self.waiting[id] -= 1;
                if self.waiting[id] == 0 {
                    self.queue.push(id);
                }
            }
            let start = if self.queue.len() > slot { slot } else { 0 };
            let links = &mut self.links[from * self.visits.len()..];
            self.weights.clear();
            let mut max = 0;
            for &id in &self.queue[start..] {
                for link in &links[2 * id..2 * id + 2] {
                    let p = if greedy {
                        link.visibility
                    } else {
                        link.pheromone * (link.visibility * link.visibility)
                    };
                    self.weights.push(p);
                    if p > self.weights[max] {
                        max = self.weights.len() - 1;
                    }
                }
            }
            let next = if greedy || (random() as f32 / u64::MAX as f32) < TAKE_BEST {
                max
            } else {
                let total = self.weights.iter().sum::<f32>();
                let mut threshold = random() as f32 * total / u64::MAX as f32;
                self.weights
                    .iter()
                    .position(|p| {
                        threshold -= p;
                        threshold <= 0.
                    })
                    .unwrap_or(self.weights.len() - 1)
            };
            let id = if slot == self.queue.len() {
                self.queue.swap_remove(next / 2)
            } else {
                self.queue.remove(start + next / 2)
            };
            let to = 2 * id + next % 2;
            let link = &mut links[to];
            if !greedy {
                link.pheromone = (1. - EVAPORATION) * link.pheromone + EVAPORATION * self.initial;
            }
            cost += self.visits[to].extra + link.length;
            route.push(to);
        }
        if greedy {
            return cost;
        }
        // Reproduce Studio's summation order for near-ties.
        route.array_windows().fold(
            self.visits[*route.last().unwrap()].extra,
            |cost, &[a, b]| {
                cost + self.visits[a].extra + self.links[a * self.visits.len() + b].length
            },
        )
    }

    fn best(&mut self) -> Vec<usize> {
        let mut random = crate::mt19937::words(5489);
        let mut route = Vec::with_capacity(self.regions.len());
        let mut best = Vec::with_capacity(self.regions.len());
        let cost = self.trace(&mut random, &mut route, true);
        self.initial = 0.1 / cost.max(f32::EPSILON);
        for link in &mut self.links {
            link.pheromone = self.initial;
        }
        let mut min = f32::INFINITY;
        let mut stale = 0;
        for _ in 0..25 {
            let prior = min;
            for _ in 0..self.regions.len().min(10) {
                let price = self.trace(&mut random, &mut route, false);
                if price < min {
                    min = price;
                    std::mem::swap(&mut route, &mut best);
                    if price == 0. {
                        return best;
                    }
                }
            }
            // Studio updates the working path after the swap, using the
            // best cost as the magnitude of reinforcement.
            for &[a, b] in route.array_windows() {
                let link = &mut self.links[a * self.visits.len() + b];
                link.pheromone =
                    (1. - EVAPORATION) * link.pheromone + EVAPORATION / (min + EPSILON);
            }
            stale = if min < prior { 0 } else { stale + 1 };
            if stale == 8 {
                break;
            }
        }
        best
    }
}

pub(super) fn schedule(
    regions: &[Region],
    rows: &[Segment],
    crossings: &[Segment],
    along: usize,
    turn: &impl Fn(usize, bool, usize, bool) -> Option<f32>,
) -> Vec<(usize, bool)> {
    // The pair of indices 2*r and 2*r+1 stores low and high scan entries.
    // The scan coordinates are (y,-x) or (-x,-y).
    if let [region] = regions {
        // The single-region fast path compares just the two internal
        // costs. On a tie Studio's first seeded visit starts high.
        let [low, high] =
            [false, true].map(|side| Visit::new(rows, crossings, region, along, side, turn));
        return region
            .rows
            .iter()
            .enumerate()
            .map(|(i, &r)| (r, reverse(rows[r], along, high.extra <= low.extra, i)))
            .collect();
    }
    let mut visits = Vec::with_capacity(2 * regions.len());
    let mut starts = Vec::new();
    for (id, r) in regions.iter().enumerate() {
        let mut pair = [false, true].map(|high| Visit::new(rows, crossings, r, along, high, turn));
        let min = pair[0].extra.min(pair[1].extra);
        for v in &mut pair {
            v.extra -= min;
        }
        visits.extend(pair);
        if r.waiting == 0 {
            starts.push(id);
        }
    }
    for line in starts.chunk_by_mut(|&a, &b| {
        rows[regions[a].rows[0]][0][1 - along] == rows[regions[b].rows[0]][0][1 - along]
    }) {
        line.reverse();
    }
    let mut links = Vec::with_capacity(visits.len().pow(2));
    for a in &visits {
        for b in &visits {
            let length = distance(a.exit, b.entry, along) * MM_PER_UNIT;
            links.push(Link {
                length,
                visibility: 1. / (length + EPSILON),
                pheromone: 0.,
            });
        }
    }
    let mut search = Search {
        regions,
        visits,
        links,
        starts,
        initial: 0.,
        queue: Vec::new(),
        waiting: Vec::new(),
        weights: Vec::new(),
    };
    let mut order = Vec::with_capacity(rows.len());
    for id in search.best() {
        for (i, &row) in regions[id / 2].rows.iter().enumerate() {
            order.push((row, reverse(rows[row], along, !id.is_multiple_of(2), i)));
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::super::{Opening, schedule_rows};

    #[test]
    fn four_way_split_preserves_studio_crossing_costs() {
        // Both directions cost 2.3 mm geometrically. Studio's first
        // two complete opposing sweeps cost 2.2999997 and 2.3 in f32.
        let rows = [
            [[0, 0], [15000, 0]],
            [[0, 400], [3000, 400]],
            [[3400, 400], [6100, 400]],
            [[6700, 400], [9000, 400]],
            [[9500, 400], [15000, 400]],
            [[0, 800], [15000, 800]],
        ];
        assert_eq!(
            schedule_rows(&rows, 420, [0, 0], Opening::Studio(&rows)),
            [
                (0, true),
                (1, false),
                (2, false),
                (3, false),
                (4, false),
                (5, true)
            ]
        );
    }

    #[test]
    fn mirrored_tip_costs_are_independent_of_the_mesh_origin() {
        // Reversing the traversal visits the same three transfers in
        // opposite order. The cheaper scan starts at the rightmost tip.
        let rows = [
            [[0, 0], [4000, 0]],
            [[100, 400], [4400, 400]],
            [[300, 800], [4600, 800]],
            [[700, 1200], [4700, 1200]],
        ];
        for dx in [0, 667001, -5000001] {
            let moved = rows.map(|row| row.map(|[x, y]| [x + dx, y]));
            assert_eq!(
                schedule_rows(&moved, 420, [0, 0], Opening::Studio(&moved)),
                [(0, true), (1, false), (2, true), (3, false)]
            );
        }
    }
}
