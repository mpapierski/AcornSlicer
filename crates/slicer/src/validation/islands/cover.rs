//! Which parts of a line have another one within reach.
use crate::{Point, Segment, geometry::{dot, sub}};
use std::ops::Range;

type XY = [f64; 2];

fn xy(p: Point) -> XY {
    p.map(|x| x as f64)
}
fn cross(a: XY, b: XY) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// A line that others touch along parts of it. Distances are in micrometres.
pub(super) struct Axis {
    from: XY,
    unit: XY,
    pub length: f64,
}

impl Axis {
    pub fn new([a, b]: Segment) -> Self {
        let from = xy(a);
        let d = sub(xy(b), from);
        let length = d[0].hypot(d[1]);
        debug_assert!(length > 0.);
        Self {
            from,
            unit: d.map(|x| x / length),
            length,
        }
    }

    // Intersect this axis with the lower strand expanded by the current
    // radius. A capsule is a rectangle and two endpoint disks. Its
    // intersection with any line is a single interval, possibly empty.
    pub fn interval(&self, [c, d]: Segment, radius: f64) -> Option<Range<f64>> {
        let c = sub(xy(c), self.from);
        let d = sub(xy(d), self.from);
        let delta = sub(d, c);
        let len = delta[0].hypot(delta[1]);
        let along = delta.map(|v| v / len);
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for p in [c, d] {
            let perpendicular = cross(self.unit, p);
            let half2 = radius * radius - perpendicular * perpendicular;
            if half2 > 0. {
                let half = half2.sqrt();
                let center = dot(self.unit, p);
                lo = lo.min(center - half);
                hi = hi.max(center + half);
            }
        }
        let mut rect = 0.0..self.length;
        // Intersect the projection and perpendicular slabs. Their open
        // boundaries exclude tangencies, including a parallel shared edge.
        for (rate, start, end) in [
            (dot(self.unit, along), dot(c, along), dot(c, along) + len),
            (
                cross(self.unit, along),
                cross(c, along) - radius,
                cross(c, along) + radius,
            ),
        ] {
            if rate.abs() < 1e-14 {
                if start >= 0. || end <= 0. {
                    rect.end = -1.;
                    break;
                }
            } else {
                let (a, b) = (start / rate, end / rate);
                rect.start = rect.start.max(a.min(b));
                rect.end = rect.end.min(a.max(b));
            }
        }
        if rect.end > rect.start {
            lo = lo.min(rect.start);
            hi = hi.max(rect.end);
        }
        let range = lo.max(0.)..hi.min(self.length);
        (range.end > range.start).then_some(range)
    }
}

/// Joins ranges that meet.
pub(super) fn union(intervals: &mut Vec<Range<f64>>) {
    intervals.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
    let mut count = 0;
    for i in 0..intervals.len() {
        if count > 0 && intervals[i].start <= intervals[count - 1].end + 1e-7 {
            intervals[count - 1].end = intervals[count - 1].end.max(intervals[i].end);
        } else {
            intervals[count] = intervals[i].clone();
            count += 1;
        }
    }
    intervals.truncate(count);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersect_both_round_caps_parallel_sides_and_crossings() {
        let x = Axis::new([[0, 0], [9000, 0]]);
        for seg in [[[2000, 300], [6000, 300]], [[6000, 300], [2000, 300]]] {
            assert_eq!(x.interval(seg, 500.), Some(1600.0..6400.0));
            assert_eq!(x.interval(seg, 300.), None);
        }
        assert_eq!(x.interval([[500, -2000], [500, 1000]], 400.), Some(100.0..900.0));
        assert_eq!(x.interval([[0, 0], [9000, 0]], 401.), Some(0.0..9000.0));
        let mut spans = vec![100.0..200., 40.0..130., 50.0..80., 350.0..400.];
        union(&mut spans);
        assert_eq!(spans, [40.0..200., 350.0..400.]);
    }
}
