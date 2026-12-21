//! Projection of a directed wall segment onto the previous material.
//! Distances here and the endpoints of intervals are in micrometres.
use crate::{Point, Regions, Segment, geometry::distance2};
use std::ops::Range;

type XY = [f64; 2];

fn xy(p: Point) -> XY {
    p.map(|x| x as f64)
}
fn sub(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: XY, b: XY) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

pub(crate) struct Axis {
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

    fn project(&self, p: Point) -> f64 {
        dot(self.unit, sub(xy(p), self.from)).clamp(0., self.length)
    }

    pub fn at(&self, distance: f64) -> XY {
        std::array::from_fn(|i| self.from[i] + self.unit[i] * distance)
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

pub(crate) fn union(intervals: &mut Vec<Range<f64>>) {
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

// Studio v02.09.02.62, PerimeterGenerator::generate_lower_polygons_series
// and traverse_loops: clip *before* simplifying the perimeter. The stored
// contour is a subsequence of source vertices, so original edges can be
// consumed once, in order, even around the closure. Project the covered
// intervals onto each final chord. A change to this mask never moves a
// seam candidate or feeds the next layer's support calculation.
pub(super) struct Reach {
    regions: Regions,
    outline: Outline,
}

impl Reach {
    pub fn new(lower: &Regions, nozzle_um: u32) -> pipeline::Result<Self> {
        let regions = crate::geometry::FinePolygons::new(lower)
            .grow(f64::from(nozzle_um) / 2.)?
            .into_regions()?;
        Ok(Self {
            outline: Outline::new(&regions),
            regions,
        })
    }

    // Each accepted fit was checked at equal fractions of arclength in
    // both directions. Use that same monotone correspondence for the
    // nozzle mask. A chord must also touch actual material, and its own
    // centreline must stay inside reach wherever coverage is claimed.
    pub fn restrict_curve(
        &self,
        source: &mut impl Iterator<Item = Segment>,
        raw: &[Point],
        curve: &crate::WallCurve,
        output: &[Point],
        axes: &[Axis],
        contact: &mut [Vec<Range<f64>>],
    ) -> pipeline::Result<()> {
        let mut intervals = Vec::new();
        let mut length = 0.;
        for i in curve.source.clone() {
            let edge = [raw[i], raw[(i + 1) % raw.len()]];
            let axis = Axis::new(edge);
            let all = 0.0..axis.length;
            for r in self.supported(edge, &axis, source, std::slice::from_ref(&all))? {
                intervals.push(length + r.start..length + r.end);
            }
            length += axis.length;
        }
        let total: f64 = axes.iter().map(|a| a.length).sum();
        if length <= 0. || total <= 0. {
            return Err("Degenerate wall curve".into());
        }
        let scale = total / length;
        union(&mut intervals);
        // Keep shared endpoints exact. The band classifier deliberately
        // treats even a very short unsupported tail as an overhang.
        for r in &mut intervals {
            r.start *= scale;
            r.end = if r.end == length {
                total
            } else {
                r.end * scale
            };
        }
        let mut start = 0.;
        let mut mask = intervals.as_slice();
        for ((i, axis), bands) in curve.output.clone().zip(axes).zip(contact) {
            let end = start + axis.length;
            while mask.first().is_some_and(|r| r.end <= start) {
                mask = &mask[1..];
            }
            let edge = [output[i], output[(i + 1) % output.len()]];
            let actual = self.supported(edge, axis, &mut std::iter::once(edge), bands)?;
            bands.clear();
            for r in mask.iter().take_while(|r| r.start < end) {
                let hi = if r.end >= end {
                    axis.length
                } else {
                    r.end - start
                };
                for b in &actual {
                    let part = b.start.max(r.start - start)..b.end.min(hi);
                    if !part.is_empty() {
                        bands.push(part);
                    }
                }
            }
            start = end;
        }
        Ok(())
    }

    pub fn supported(
        &self,
        edge: Segment,
        axis: &Axis,
        source: &mut impl Iterator<Item = Segment>,
        contact: &[Range<f64>],
    ) -> pipeline::Result<Vec<Range<f64>>> {
        let project = |p| {
            if p == edge[0] {
                0.
            } else if p == edge[1] {
                axis.length
            } else {
                axis.project(p)
            }
        };
        let mut covered = Vec::new();
        let mut from = edge[0];
        while from != edge[1] {
            let Some([a, b]) = source.next() else {
                return Err("Missing wall vertex after simplification".into());
            };
            if a != from {
                return Err("Wall traversal changed during simplification".into());
            }
            from = b;
            if contact.is_empty() {
                continue;
            }
            let mut add = |[p, q]: Segment| {
                let (lo, hi) = (project(p), project(q));
                for r in contact {
                    let part = r.start.max(lo.min(hi))..r.end.min(lo.max(hi));
                    if !part.is_empty() {
                        covered.push(part);
                    }
                }
            };
            // Only clip when the raw edge can touch a mask boundary.
            let boundary = self.outline.local([a, b], 0, 0);
            if boundary.edges.is_empty() {
                if boundary.inside(xy(a)) {
                    add([a, b]);
                }
            } else {
                for piece in crate::geometry::inside(&self.regions, [a, b])? {
                    add(piece);
                }
            }
        }
        union(&mut covered);
        Ok(covered)
    }
}

pub(super) struct Outline {
    edges: Vec<[XY; 2]>,
}

impl Outline {
    pub fn new(regions: &Regions) -> Self {
        let edges = regions
            .iter()
            .flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
            .map(|(&a, &b)| [xy(a), xy(b)])
            .collect();
        Self { edges }
    }

    // Keep only nearby boundary edges for distance and the edges that
    // can intersect a +X ray anywhere on this segment for the inside test.
    pub fn local(&self, [a, b]: Segment, width: i64, nozzle: u32) -> Boundary {
        let half = width as f64 / 2.;
        let range = half + f64::from(nozzle) / 2.;
        let margin = range.max(half);
        let (left, right) = (a[0].min(b[0]) as f64, a[0].max(b[0]) as f64);
        let (bottom, top) = (a[1].min(b[1]) as f64, a[1].max(b[1]) as f64);
        let mut edges = Vec::new();
        let mut rays = Vec::new();
        for &[p, q] in &self.edges {
            let high = p[1].max(q[1]);
            let low = p[1].min(q[1]);
            let x = p[0].max(q[0]);
            if high < bottom - margin || low > top + margin || x < left - margin {
                continue;
            }
            if p[0].min(q[0]) <= right + margin {
                edges.push([p, q]);
            }
            if high > bottom && low <= top && x >= left {
                rays.push([p, q]);
            }
        }
        Boundary {
            edges,
            rays,
            half,
            range,
        }
    }
}

pub(super) struct Boundary {
    edges: Vec<[XY; 2]>,
    rays: Vec<[XY; 2]>,
    half: f64,
    range: f64,
}
impl Boundary {
    fn inside(&self, [x, y]: XY) -> bool {
        let mut inside = false;
        for &[p, q] in &self.rays {
            if (p[1] > y) != (q[1] > y) && x < p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]) {
                inside = !inside;
            }
        }
        inside
    }

    pub(super) fn signed(&self, p: XY) -> f64 {
        let d = self
            .edges
            .iter()
            .map(|&[a, b]| distance2(p, a, b))
            .fold(f64::INFINITY, f64::min)
            .sqrt();
        if self.inside(p) { -d } else { d }
    }

    // The first sampling plane is half a quarter from the fully seated
    // edge. The positive extreme is one nozzle radius outside material.
    // Quantise the degree independently of the configured feed values.
    pub fn degree(&self, p: XY) -> u16 {
        let signed = self.signed(p);
        let fraction = (self.half + signed) / self.range;
        if fraction <= 0.125 {
            return 0;
        }
        (1000. + 4000. * (fraction - 0.125) / 0.875).round().min(4000.) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chords_intersect_source_reach_actual_reach_and_contact() {
        let lower = vec![vec![[-100, -500], [4100, -500], [4100, 0], [-100, 0]]];
        let reach = Reach::new(&lower, 400).unwrap();
        let a = [[0, 195], [2000, 205], [4000, 195]];
        let b = [[0, 195], [650, 195], [4000, 195]];
        for (raw, sampled) in [(a, b), (b, a)] {
            let curve = crate::WallCurve {
                wall: 0,
                source: 0..2,
                output: 0..2,
                center_nm: [0; 2],
                sweep_urad: 0,
            };
            let mut source = crate::geometry::edges(&raw).take(2);
            let axes = [
                Axis::new([sampled[0], sampled[1]]),
                Axis::new([sampled[1], sampled[2]]),
            ];
            let mut contact = vec![vec![500.0..axes[0].length], vec![0.0..axes[1].length]];
            reach
                .restrict_curve(&mut source, &raw, &curve, &sampled, &axes, &mut contact)
                .unwrap();
            assert!(source.next().is_none());
            let mut ranges: Vec<_> = contact[0].clone();
            ranges.extend(
                contact[1]
                    .iter()
                    .map(|r| r.start + axes[0].length..r.end + axes[0].length),
            );
            union(&mut ranges);
            assert_eq!(ranges.len(), 2);
            assert_eq!(ranges[0].start, 500.);
            assert!((ranges[0].end - 1000.).abs() < 0.1);
            assert!((ranges[1].start - 3000.).abs() < 0.1);
            assert_eq!(contact[1].last().unwrap().end, axes[1].length);
        }
    }

    #[test]
    fn reach_preserves_a_shallow_excursion_removed_by_simplification() {
        let lower = vec![vec![[-100, -500], [4100, -500], [4100, 0], [-100, 0]]];
        let reach = Reach::new(&lower, 400).unwrap();
        let edge = [[0, 195], [4000, 195]];
        let axis = Axis::new(edge);
        let raw = [edge[0], [2000, 205], edge[1]];
        let mut source = crate::geometry::edges(&raw).take(2);
        let covered = reach
            .supported(edge, &axis, &mut source, &[500.0..3500., 3600.0..4000.])
            .unwrap();
        assert_eq!(covered, [500.0..1000., 3000.0..3500., 3600.0..4000.]);
        assert!(
            reach
                .supported(edge, &axis, &mut std::iter::empty(), &[])
                .is_err()
        );
    }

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

    #[test]
    fn signed_distance_handles_holes_and_both_wall_directions() {
        let outline = Outline::new(&vec![
            vec![[0, 0], [3000, 0], [3000, 3000], [0, 3000]],
            vec![[1000, 1000], [1000, 2000], [2000, 2000], [2000, 1000]],
        ]);
        for edge in [[[0, 1500], [3000, 1500]], [[3000, 1500], [0, 1500]]] {
            let b = outline.local(edge, 420, 400);
            assert_eq!(b.degree([500., 1500.]), 0);
            assert_eq!(b.degree([1500., 1500.]), 4000);
            assert_eq!(b.degree([100., 1500.]), b.degree([900., 1500.]));
            assert!(b.degree([1050., 1500.]) > b.degree([900., 1500.]));
        }
    }
}
