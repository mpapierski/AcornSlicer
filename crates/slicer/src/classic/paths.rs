// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, VariableWidth::thick_polyline_to_extrusion_paths_2.
//! Keep joined width runs in one reversible path until motion planning.
use super::axis::{Chain, Sample, length, xy};
use crate::{Ring, Segment, WallStart, geometry, wall_starts};
use pipeline::{Artifact, Result, Stage};

#[derive(Default, Hash, Clone, Debug, PartialEq, Eq)]
pub struct GapPaths {
    pub paths: Vec<GapPath>,
}

#[derive(Hash, Clone, Debug, PartialEq, Eq)]
pub struct GapPath {
    pub thin_wall: bool,
    pub points: Ring,
    /// One physical extrusion width per edge in forward order.
    pub widths_um: Vec<i64>,
}
impl GapPath {
    pub fn segments(&self) -> impl DoubleEndedIterator<Item = (Segment, i64)> + '_ {
        self.points
            .array_windows()
            .copied()
            .zip(self.widths_um.iter().copied())
    }
    pub fn length_um(&self) -> f64 {
        self.segments().map(|([a, b], _)| length(a, b)).sum()
    }
    pub fn fill(&self) -> crate::Fill {
        if self.thin_wall {
            crate::Fill::ThinWall
        } else {
            crate::Fill::Gap
        }
    }
}
impl GapPaths {
    pub(crate) fn bytes(&self) -> usize {
        self.paths.capacity() * size_of::<GapPath>()
            + self
                .paths
                .iter()
                .map(|p| {
                    p.points.capacity() * size_of::<crate::Point>()
                        + p.widths_um.capacity() * size_of::<i64>()
                })
                .sum::<usize>()
    }
}

pub(super) fn extrusion(chain: Chain, extra: i64, thin_wall: bool) -> Option<GapPath> {
    const TOLERANCE: f64 = 50.;
    let mut samples = vec![chain[0]];
    for [a, b] in chain.array_windows() {
        let n = ((b.spacing - a.spacing).abs() / TOLERANCE).ceil().max(1.) as usize;
        let delta = geometry::sub(xy(b.p), xy(a.p));
        for step in 1..=n {
            let t = step as f64 / n as f64;
            let p = geometry::along(xy(a.p), delta, t).map(|x| x.round() as i64);
            let spacing = a.spacing + t * (b.spacing - a.spacing);
            if samples.last()?.p != p {
                samples.push(Sample { p, spacing });
            }
        }
    }
    let mut path = GapPath {
        thin_wall,
        points: vec![samples[0].p],
        widths_um: vec![],
    };
    let mut start = 0;
    while start + 1 < samples.len() {
        let mut low = samples[start].spacing;
        let mut high = low;
        let mut sum = 0.;
        let mut total = 0.;
        let mut end = start;
        for [a, b] in samples[start..].array_windows() {
            low = low.min(b.spacing);
            high = high.max(b.spacing);
            if end > start && high - low > TOLERANCE {
                break;
            }
            let d = length(a.p, b.p);
            total += d;
            sum += d * (a.spacing + b.spacing) / 2.;
            end += 1;
        }
        let width = (sum / total).round().max(1.) as i64 + extra;
        for v in &samples[start + 1..=end] {
            path.points.push(v.p);
            path.widths_um.push(width);
        }
        start = end;
    }
    (!path.widths_um.is_empty()).then_some(path)
}

/// Closed gap loops use a nearby wall exit. Keep this choice downstream
/// of coverage and contact classification so seam edits cannot reslice fill.
#[derive(Hash)]
pub(crate) struct StartLoops(pub u32);
impl Stage for StartLoops {
    type Input = (Artifact<GapPaths>, Artifact<Vec<WallStart>>);
    type Output = GapPaths;
    const NAME: &'static str = "Gap starts";
    fn settings(&self) -> String {
        format!("Project wall exits · {} µm loop gap", self.0)
    }
    fn run(&self, (paths, starts): &Self::Input) -> Result<GapPaths> {
        let mut result = GapPaths::default();
        for p in &paths.paths {
            if p.points.first() != p.points.last() || p.widths_um.len() < 3 {
                result.paths.push(p.clone());
                continue;
            }
            let ring = &p.points[..p.widths_um.len()];
            let (edge, entry) = starts
                .iter()
                .map(|s| {
                    let (i, q) = wall_starts::project(ring, s.exit);
                    (length(q, s.exit), i, q)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map_or((0, ring[0]), |(_, i, q)| (i, q));
            let start = WallStart::new(ring, edge, entry, self.0);
            let mut out = GapPath {
                thin_wall: p.thin_wall,
                points: vec![entry],
                widths_um: vec![],
            };
            for i in 0..start.segments {
                out.points.push(start.piece(ring, i)[1]);
                out.widths_um.push(p.widths_um[(i + edge) % ring.len()]);
            }
            result.paths.push(out);
        }
        Ok(result)
    }
    fn bytes(out: &GapPaths) -> usize {
        out.bytes()
    }
}
