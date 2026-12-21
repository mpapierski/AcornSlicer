// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, construct_anchored_polygon, PrintObject.cpp
//! 3264–3431. Use horizontal sections in the local bridge frame.
use super::{Line, Regions, Segment, Sweep, bounds};
use crate::{Point, Ring, geometry::FinePolygons};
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
            if i128::from(next[0] - prev[0]).pow(2) >= 35 * i128::from(p).pow(2) {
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

/// Exterior stops on the 10 nm grid, before rotating each seed. A guide
/// rounded onto the section can be skipped in favour of the next row.
pub(super) struct Supports(Vec<Segment>);

impl Supports {
    pub(super) fn for_bank(
        bank: &crate::geometry::FineRegions,
        projected: &[Segment],
        detail: Option<&super::GuideDetail>,
    ) -> Result<Self> {
        // PrintObject.cpp 3525, 3577–3581. Only a reconstructed sparse
        // walk supplies native intersections. The orientation adjustments
        // for voting can change the rounding of a sloped intersection.
        if let Some(super::GuideDetail::Grid {
            chains,
            on_lattice: true,
        }) = detail
        {
            return super::guides::clip(bank.working_rings(), chains).map(Self);
        }
        Ok(Self::from_um(projected))
    }

    pub(super) fn from_um(segments: &[Segment]) -> Self {
        let mut out = Self(Vec::with_capacity(segments.len()));
        out.extend_um(segments.iter().copied());
        out
    }

    pub(super) fn extend_um(&mut self, segments: impl Iterator<Item = Segment>) {
        self.0
            .extend(segments.map(|s| s.map(|p| p.map(|x| x * FinePolygons::UNITS_PER_UM))));
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
}

pub(super) fn construct(
    area: &Regions,
    anchors: &Supports,
    limits: &crate::geometry::FineRegions,
    line: Line,
    sweep: Sweep,
) -> Result<FinePolygons> {
    // Studio traces increasing X after rotation by PI/2 − bearing.
    // Our horizontal sections therefore advance opposite the raster normal.
    let frame = sweep.axis.frame().reversed(!sweep.reverse);
    // Quantizing either set of edges to whole micrometres before the
    // strict exterior comparison can select a different anchor.
    let scale = FinePolygons::UNITS_PER_UM;
    let project = |point: Point| frame.project(point.map(|v| v * scale));
    let area: Regions = area
        .iter()
        .map(|r| r.iter().copied().map(project).collect())
        .collect();
    let [[_, lo], [_, hi]] = bounds(&area);
    let edges: Vec<_> = super::edges(&area).collect();
    // PrintObject.cpp 3545–3577. Unioning a seed with the expansion
    // area may split a sloped edge. A rounded split vertex can move
    // that edge across the section and masquerade as an exterior bank.
    let anchors: Vec<_> = anchors
        .0
        .iter()
        .map(|s| s.map(|p| frame.project(p)))
        .chain(
            limits
                .working_rings()
                .iter()
                .flat_map(|r| crate::geometry::edges(r))
                .map(|s| s.map(|p| frame.project(p))),
        )
        .collect();
    let p = line.pitch_um * scale;
    let width = line.width_um * scale;
    if (hi - lo) / p >= 100_000 {
        return Err("Too many bridge sections".into());
    }
    let mut traces: Vec<Trace> = vec![];
    let mut polygons = vec![];
    // Studio keeps only intervals whose midpoint is strictly inside.
    // The sample on the minimum extent is tangent (or lies exactly on a
    // horizontal edge). Counting it adds a full pitch on flat banks.
    for y in (lo + p..hi).step_by(p as usize) {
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
                a = stops[low - 1] - width;
            }
            if let Some(x) = stops.get(stops.partition_point(|&x| x <= b)) {
                b = x + width;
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
    FinePolygons::from_sections(&polygons, |p| frame.restore(p))
}

// Adapt the coverage and longest-span ranking of Studio's
// BridgeDetector::detect_angle to the sparse contact lines. Only used if
// no angular window won a majority. Measure coverage of the original
// sections, excluding extra length travelled to reach either bank.
pub(super) fn choose(
    area: &Regions,
    anchors: &[Segment],
    line: Line,
    candidates: &[Sweep],
) -> Result<Sweep> {
    if candidates.len() == 1 {
        return Ok(candidates[0]);
    }
    let mut scores = Vec::new();
    let pitch = line.pitch_um;
    for &sweep in candidates {
        let frame = sweep.axis.frame();
        let body = frame.project_area(area);
        let [[_, lo], [_, hi]] = bounds(&body);
        if (hi - lo) / pitch >= 100_000 {
            return Err("Too many bridge sections".into());
        }
        let edges: Vec<_> = super::edges(&body).collect();
        let stops: Vec<_> = anchors
            .iter()
            .map(|s| s.map(|p| frame.project(p)))
            .collect();
        // Subtract unsupported length from the same material for every
        // direction. A finite raster has a different number of rows at
        // each angle even when both directions span the whole region.
        let mut missing = 0i128;
        let mut observed = false;
        let mut longest = 0;
        for y in (lo + pitch / 2..hi).step_by(pitch as usize) {
            let contacts = crossings(&stops, y);
            for &[a, b] in crossings(&edges, y).as_chunks::<2>().0 {
                let left = contacts.partition_point(|&x| x < a);
                let right = contacts.partition_point(|&x| x <= b);
                if a >= b {
                    continue;
                }
                if left == 0 || right == contacts.len() {
                    missing += i128::from(b - a);
                } else {
                    observed = true;
                    for pair in contacts[left - 1..=right].array_windows::<2>() {
                        longest = longest.max(pair[1] - pair[0]);
                    }
                }
            }
        }
        if observed {
            scores.push((missing, longest, sweep));
        }
    }
    let Some(least) = scores.iter().map(|s| s.0).min() else {
        return Ok(candidates[0]);
    };
    Ok(scores
        .into_iter()
        .filter(|s| s.0 - least < i128::from(pitch))
        .min_by_key(|s| s.1)
        .unwrap()
        .2)
}
