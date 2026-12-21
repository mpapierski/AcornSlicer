// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, construct_anchored_polygon, PrintObject.cpp
//! 3264–3431. Use horizontal sections in the local bridge frame.
use super::{BridgeDirection, Line, Regions, Segment, bounds, geometry};
use crate::Ring;
use pipeline::Result;

struct Trace {
    left: Ring,
    right: Ring,
}

impl Trace {
    fn new([a, b]: Segment, p: i64) -> Self {
        Self {
            left: vec![[a[0], a[1] - p / 2], a],
            right: vec![[b[0], b[1] - p / 2], b],
        }
    }
    fn overlaps(&self, [a, b]: Segment) -> bool {
        self.left.last().unwrap()[0] < b[0] && self.right.last().unwrap()[0] >= a[0]
    }
    fn push(&mut self, section: Segment, p: i64) {
        for (side, next) in [&mut self.left, &mut self.right].into_iter().zip(section) {
            let prev = *side.last().unwrap();
            if (next[0] - prev[0]).pow(2) + p * p >= 36 * p * p {
                side.push([prev[0], prev[1] + p / 2]);
                side.push([next[0], next[1] - p / 2]);
            }
            side.push(next);
        }
    }
    fn finish(mut self, pad: i64) -> Ring {
        if pad > 0 {
            for side in [&mut self.left, &mut self.right] {
                let [x, y] = *side.last().unwrap();
                side.push([x, y + pad]);
            }
        }
        self.left.reverse();
        self.left.extend(self.right);
        self.left
    }
}

fn crossings(lines: &[Segment], y: i64) -> Vec<i64> {
    let mut xs = vec![];
    for &[a, b] in lines {
        if (a[1] > y) != (b[1] > y) {
            let t = (y - a[1]) as f64 / (b[1] - a[1]) as f64;
            xs.push(a[0] + ((b[0] - a[0]) as f64 * t).round() as i64);
        }
    }
    xs.sort_unstable();
    xs
}

pub(super) fn construct(
    area: &Regions,
    anchors: &[Segment],
    line: Line,
    axis: BridgeDirection,
) -> Result<Regions> {
    let frame = axis.frame();
    let area = frame.project_area(area);
    let [[_, lo], [_, hi]] = bounds(&area);
    let edges: Vec<_> = super::edges(&area).collect();
    let anchors: Vec<_> = anchors
        .iter()
        .map(|s| s.map(|p| frame.project(p)))
        .collect();
    let p = line.pitch_um;
    if (hi - lo) / p >= 100_000 {
        return Err("Too many bridge sections".into());
    }
    let mut traces: Vec<Trace> = vec![];
    let mut polygons = vec![];
    for y in (lo..hi).step_by(p as usize) {
        let stops = crossings(&anchors, y);
        let mut sections: Vec<Segment> = vec![];
        for &[mut a, mut b] in crossings(&edges, y).as_chunks::<2>().0 {
            if a == b {
                continue;
            }
            // Extend to the nearest strictly exterior crossing plus one
            // bead width. Overlapping extensions form a single section.
            let low = stops.partition_point(|&x| x < a);
            if low > 0 {
                a = stops[low - 1] - line.width_um;
            }
            if let Some(x) = stops.get(stops.partition_point(|&x| x <= b)) {
                b = x + line.width_um;
            }
            if let Some([left, right]) = sections.last_mut()
                && right[0] >= a
            {
                left[0] = left[0].min(a);
                right[0] = right[0].max(b);
            } else {
                sections.push([[a, y], [b, y]]);
            }
        }
        let mut next = Vec::new();
        for mut trace in traces {
            if let Some(i) = sections.iter().position(|&s| trace.overlaps(s)) {
                trace.push(sections.remove(i), p);
                next.push(trace);
            } else {
                polygons.push(trace.finish(p / 2));
            }
        }
        next.extend(sections.into_iter().map(|s| Trace::new(s, p)));
        traces = next;
    }
    polygons.extend(traces.into_iter().map(|t| t.finish(0)));
    let mut out = geometry::normalize(&polygons)?;
    for point in out.iter_mut().flatten() {
        *point = frame.restore(*point)
    }
    geometry::normalize(&out)
}
