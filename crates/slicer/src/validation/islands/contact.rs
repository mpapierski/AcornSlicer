use super::IslandAudit;
use crate::{Point, Segment, geometry::cross, validation::area::distance2};

pub(crate) struct Stroke {
    pub ends: Segment,
    pub(crate) width: i64,
    // Twice the coordinates, preserving half-micron radii.
    low: Point,
    high: Point,
}

fn xy(p: Point) -> [f64; 2] {
    p.map(|x| x as f64)
}

impl Stroke {
    pub(crate) fn new([a, b]: Segment, width: i64) -> Self {
        Self {
            ends: [a, b],
            width,
            low: std::array::from_fn(|i| 2 * a[i].min(b[i]) - width),
            high: std::array::from_fn(|i| 2 * a[i].max(b[i]) + width),
        }
    }

    pub(super) fn near(&self, point: Point, gap: u32) -> bool {
        let [a, b] = self.ends.map(xy);
        distance2(xy(point), a, b) <= (self.width as f64 / 2. + f64::from(gap)).powi(2)
    }

    fn touches(&self, other: &Self) -> bool {
        let [a, b] = self.ends;
        let [c, d] = other.ends;
        let opposite = |p, q, x, y| cross(p, q, x).signum() * cross(p, q, y).signum() < 0;
        if opposite(a, b, c, d) && opposite(c, d, a, b) {
            return true;
        }
        // Tangency has no overlap area.
        let limit = ((self.width + other.width) as f64 / 2.).powi(2);
        let [a, b, c, d] = [a, b, c, d].map(xy);
        distance2(a, c, d) < limit
            || distance2(b, c, d) < limit
            || distance2(c, a, b) < limit
            || distance2(d, a, b) < limit
    }
}

// Enumerate candidate contacts once, sweeping along the shorter typical
// extent. Never join two groups through a stroke on the previous layer.
pub(crate) fn contacts(paths: &[Stroke], n: usize, mut visit: impl FnMut(usize, usize)) {
    let span = |axis: usize| {
        paths
            .iter()
            .map(|p| i128::from(p.high[axis] - p.low[axis]))
            .sum::<i128>()
    };
    let x = usize::from(span(1) < span(0));
    let y = 1 - x;
    let mut order: Vec<_> = (0..paths.len()).collect();
    order.sort_unstable_by_key(|&i| paths[i].low[x]);
    let mut active: Vec<usize> = Vec::new();
    for i in order {
        let p = &paths[i];
        active.retain(|&j| {
            let q = &paths[j];
            if q.high[x] <= p.low[x] {
                return false;
            }
            if (i < n || j < n) && p.low[y] < q.high[y] && q.low[y] < p.high[y] && p.touches(q) {
                visit(i.min(j), i.max(j));
            }
            true
        });
        active.push(i);
    }
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

// Contacts on opposite banks can put a void entirely inside the
// footprint's convex hull. Measure the actual unsupported distance
// along the path as well, using the same candidate pairs.
fn longest_spans(paths: &[Stroke], walls: usize, n: usize, below: &[(usize, usize)]) -> [u64; 2] {
    use crate::overhang::support::{Axis, union};
    let mut coverage = vec![vec![]; n];
    let axes: Vec<_> = paths[..n].iter().map(|s| Axis::new(s.ends)).collect();
    for &(i, j) in below {
        let reach = (paths[i].width + paths[j].width) as f64 / 2.;
        if let Some(range) = axes[i].interval(paths[j].ends, reach) {
            coverage[i].push(range);
        }
    }
    let mut maxima = [0_f64; 2];
    let mut start = 0;
    while start < n {
        let longest = &mut maxima[usize::from(start >= walls)];
        let mut i = start;
        let mut offset = 0.;
        let mut first = None;
        let mut last = 0.;
        loop {
            union(&mut coverage[i]);
            for contact in &coverage[i] {
                first.get_or_insert(offset + contact.start);
                *longest = longest.max(offset + contact.start - last);
                last = offset + contact.end;
            }
            offset += axes[i].length;
            i += 1;
            // Each fill stroke stands alone. Wall loops are contiguous
            // in the collected paths, regardless of print order.
            if i >= walls
                || paths[i - 1].ends[1] == paths[start].ends[0]
                || paths[i - 1].ends[1] != paths[i].ends[0]
            {
                break;
            }
        }
        let closed = start < walls && paths[i - 1].ends[1] == paths[start].ends[0];
        let tail = offset - last + if closed { first.unwrap_or(0.) } else { 0. };
        *longest = longest.max(tail);
        start = i;
    }
    maxima.map(|mm| (mm - 1e-7).ceil() as u64)
}

pub(super) fn analyze(paths: &[Stroke], walls: usize, bed: bool, out: &mut IslandAudit) {
    let n = out.deposits;
    if n == 0 {
        return;
    }
    let mut parent: Vec<_> = (0..n).collect();
    let mut below = Vec::new();
    let mut supported = vec![bed; walls];
    contacts(paths, n, |i, j| {
        if j < n {
            let (a, b) = (root(&mut parent, i), root(&mut parent, j));
            parent[a.max(b)] = a.min(b);
        } else {
            if i < walls {
                supported[i] = true;
            }
            below.push((i, j));
        }
    });
    out.overhangs = supported
        .into_iter()
        .zip(paths)
        .filter_map(|(touching, s)| (!touching).then_some(s.ends))
        .collect();
    out.overhangs.sort_unstable();
    if !bed {
        [out.free_wall_um, out.free_line_um] = longest_spans(paths, walls, n, &below);
    }
    let mut landings = vec![Vec::new(); n];
    for (i, j) in below {
        landings[root(&mut parent, i)].extend(paths[j].ends);
    }
    let mut farthest2 = 0.;
    for (i, stroke) in paths[..n].iter().enumerate() {
        let r = root(&mut parent, i);
        let contact = &mut landings[r];
        // The smallest index is always the representative.
        if r == i {
            out.groups += 1;
            if !bed && contact.is_empty() {
                out.detached.push(stroke.ends[0]);
            }
            hull(contact);
        }
        if contact.is_empty() {
            continue;
        }
        // Distance to a convex set is convex along each line. It suffices
        // to test endpoints, including those of a bridge between pillars.
        for point in stroke.ends {
            let d2 = outside2(point, contact);
            if d2 > farthest2 {
                farthest2 = d2;
                out.farthest = Some(point);
            }
        }
    }
    out.max_reach_um = farthest2.sqrt().ceil() as u64;
}

fn hull(points: &mut Vec<Point>) {
    points.sort_unstable();
    points.dedup();
    if points.len() <= 2 {
        return;
    }
    let mut boundary = Vec::new();
    for reverse in [false, true] {
        let start = boundary.len();
        for i in 0..points.len() {
            let p = points[if reverse { points.len() - 1 - i } else { i }];
            while boundary.len() >= start + 2
                && cross(boundary[boundary.len() - 2], boundary[boundary.len() - 1], p) <= 0
            {
                boundary.pop();
            }
            boundary.push(p);
        }
        boundary.pop();
    }
    *points = boundary;
}

fn outside2(point: Point, hull: &[Point]) -> f64 {
    if hull.len() <= 2 {
        return distance2(xy(point), xy(hull[0]), xy(hull[hull.len() - 1]));
    }
    let mut best = f64::INFINITY;
    for (&a, &b) in hull.iter().zip(hull.iter().cycle().skip(1)) {
        if cross(a, b, point) < 0 {
            best = best.min(distance2(xy(point), xy(a), xy(b)));
        }
    }
    if best.is_infinite() { 0. } else { best }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_strands_touch_but_contact_at_zero_area_does_not_count() {
        let a = Stroke::new([[0, 0], [10000, 0]], 401);
        let b = Stroke::new([[5000, -5000], [5000, 5000]], 420);
        let other = |y| Stroke::new([[2500, y], [7500, y]], 399);
        assert!(a.touches(&b));
        assert!(a.touches(&other(399)));
        assert!(!a.touches(&other(400)));
        assert!(!a.touches(&other(401)));
    }

    #[test]
    fn uninterrupted_gaps_wrap_at_a_wall_seam_but_stop_between_lines() {
        let p = |a, b| Stroke::new([a, b], 400);
        let ring = [
            p([0, 0], [10000, 0]),
            p([10000, 0], [10000, 10000]),
            p([10000, 10000], [0, 10000]),
            p([0, 10000], [0, 0]),
            p([5000, -1000], [5000, 11000]),
        ];
        assert_eq!(longest_spans(&ring, 4, 4, &[(0, 4), (2, 4)]), [19200, 0]);
        assert_eq!(longest_spans(&ring, 0, 4, &[(0, 4), (2, 4)]), [0, 10000]);
        assert_eq!(longest_spans(&ring, 4, 4, &[]), [40000, 0]);
    }

    #[test]
    fn groups_do_not_join_through_the_previous_layer() {
        let strokes = [
            Stroke::new([[0, 0], [0, 2000]], 400),
            Stroke::new([[5000, 0], [5000, 2000]], 400),
            Stroke::new([[0, 0], [5000, 0]], 400),
        ];
        let mut out = IslandAudit {
            deposits: 2,
            ..Default::default()
        };
        analyze(&strokes, 2, false, &mut out);
        assert_eq!((out.groups, out.max_reach_um), (2, 2000));
        assert!(out.detached.is_empty());
    }
}
