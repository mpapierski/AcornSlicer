// SPDX-License-Identifier: AGPL-3.0-only
//! PerimeterGenerator::traverse_loops (Studio v02.09.02.62). Cut the
//! original perimeter at the lower layer's first and last support masks,
//! then where detect_overhang_degree starts a new path between them,
//! before fitting each section. These samples describe candidate
//! openings, never extra print moves.
use super::{Bands, Outline};
use crate::{
    Point, Ring,
    geometry::{self, FinePolygons, FineRegions},
    resolution::{SeamSection, WallSamples},
};
use pipeline::{Artifact, Result};
use std::collections::{BTreeMap, btree_map::Entry};

const SCALE: i64 = FinePolygons::UNITS_PER_UM;

struct Masks {
    seated: Vec<Ring>,
    bands: Bands,
}

pub(super) fn crossings(
    samples: &WallSamples,
    lower: Option<&Artifact<FineRegions>>,
    nozzle_um: u32,
) -> Result<BTreeMap<usize, SeamSection>> {
    let mut out = BTreeMap::new();
    let Some(lower) = lower else {
        return Ok(out);
    };
    let shape = lower.polygons();
    let reach = shape.miter(f64::from(nozzle_um) / 2.)?.into_working_rings();
    let mut masks = BTreeMap::new();
    for (i, w) in samples.paths.loops.iter().enumerate() {
        if w.depth != 0 || w.points.len() < 3 {
            continue;
        }
        let width = w.width_um;
        if let Entry::Vacant(slot) = masks.entry(width) {
            let (inner, outer) = Bands::offsets(width, nozzle_um);
            let seated = shape.miter(inner)?.into_working_rings();
            let bands = Bands {
                outline: Outline::new(&seated),
                nozzle_um: nozzle_um
                    .checked_mul(SCALE as u32)
                    .ok_or("Nozzle exceeds section grid")?,
                span: (outer - inner) * SCALE as f64,
            };
            slot.insert(Masks { seated, bands });
        }
        let ring = samples
            .detail
            .restore(i, &w.points, [0; 2])
            .unwrap_or_else(|| w.points.iter().map(|p| p.map(|x| x * SCALE)).collect());
        if let Some(section) = masks[&width].split(&ring, &reach, width * SCALE)? {
            out.insert(i, section);
        }
    }
    Ok(out)
}

impl Masks {
    fn split(&self, ring: &Ring, reach: &[Ring], width: i64) -> Result<Option<SeamSection>> {
        // An open intersection returns the two ends of each retained
        // run. A complete loop or a tangent has no distinct crossing.
        let mut ends = Vec::new();
        for mask in [reach, self.seated.as_slice()] {
            for path in geometry::clip_contour(ring, mask)? {
                let (a, b) = (path[0], path[path.len() - 1]);
                if a != b {
                    ends.extend([a, b]);
                }
            }
        }
        if ends.is_empty() {
            return Ok(None);
        }
        ends.sort_unstable();
        ends.dedup();
        let mut at_vertex = vec![false; ring.len()];
        let mut crossings = Vec::new();
        let xy = |p: Point| p.map(|x| x as f64);
        for p in ends {
            // A real boundary at a vertex can separate fragments which
            // quantize to the same tenth-degree. Keep the vertex once.
            let mut matching = ring.iter().enumerate().filter(|(_, q)| **q == p);
            if let Some((i, _)) = matching.next() {
                if matching.next().is_some() {
                    return Ok(None);
                }
                at_vertex[i] = true;
                continue;
            }
            // Clipping rounds each coordinate by less than a tick. Use
            // the point only if it can belong to exactly one source edge.
            let mut candidates = geometry::edges(ring)
                .enumerate()
                .filter(|(_, [a, b])| geometry::distance2(xy(p), xy(*a), xy(*b)) <= 2.);
            let Some((i, [a, b])) = candidates.next() else {
                return Ok(None);
            };
            if candidates.next().is_some() {
                return Ok(None);
            }
            let project = |p: Point| p.map(|x| (x as f64 / SCALE as f64).round() as i64);
            if project(p) == project(a) {
                at_vertex[i] = true;
            } else if project(p) == project(b) {
                at_vertex[(i + 1) % ring.len()] = true;
            } else {
                let along = (0..2)
                    .map(|k| i128::from(p[k] - a[k]) * i128::from(b[k] - a[k]))
                    .sum::<i128>();
                crossings.push((i, along, p));
            }
        }
        crossings.sort_unstable();
        let mut points = Vec::with_capacity(ring.len() + crossings.len());
        let mut anchors = Vec::with_capacity(crossings.len());
        let mut it = crossings.into_iter().peekable();
        for (i, &point) in ring.iter().enumerate() {
            if at_vertex[i] {
                anchors.push(points.len());
            }
            points.push(point);
            while let Some((_, _, cut)) = it.next_if(|&(edge, _, _)| edge == i) {
                anchors.push(points.len());
                points.push(cut);
            }
        }
        // Every source edge between the two masks is classified again,
        // including the fragments either side of a crossing.
        let middle: Vec<bool> = geometry::edges(&points)
            .map(|[a, b]| {
                let mid = [(a[0] + b[0]) as f64 * 0.5, (a[1] + b[1]) as f64 * 0.5];
                winding(reach, mid) != 0 && winding(&self.seated, mid) == 0
            })
            .collect();
        let Some(first) = middle.iter().position(|&m| !m) else {
            return Ok(None);
        };
        let n = points.len();
        let mut cuts = Vec::new();
        let mut i = first;
        for _ in 0..n {
            i = (i + 1) % n;
            if !middle[i] || middle[(i + n - 1) % n] {
                continue;
            }
            let mut pieces = Vec::new();
            let mut j = i;
            while middle[j] {
                self.split_edge(j, points[j], points[(j + 1) % n], width, &mut pieces);
                j = (j + 1) % n;
            }
            let mut previous = None;
            for piece in pieces {
                let base = base_degree(piece.degree);
                if previous.is_some_and(|b| b != base) {
                    cuts.push((piece.edge, piece.along, piece.a));
                }
                previous = Some(base);
            }
        }
        cuts.sort_unstable();
        let mut ring = Vec::with_capacity(n + cuts.len());
        let mut index = Vec::with_capacity(n);
        let mut changes = Vec::new();
        let mut it = cuts.into_iter().peekable();
        for (i, &point) in points.iter().enumerate() {
            index.push(ring.len());
            ring.push(point);
            while let Some((_, along, cut)) = it.next_if(|&(edge, _, _)| edge == i) {
                if along == 0 {
                    changes.push(ring.len() - 1);
                } else if ring.last() != Some(&cut) && points[(i + 1) % n] != cut {
                    changes.push(ring.len());
                    ring.push(cut);
                }
            }
        }
        changes.dedup();
        Ok(Some(SeamSection {
            changes,
            points: ring,
            crossings: anchors.into_iter().map(|j| index[j]).collect(),
        }))
    }

    // OverhangDetector.hpp SplitLines, check_degree and smoothing_degrees.
    // An edge at least two cut lengths long keeps a cut length at either
    // end, both measured at their own midpoints. The middle interpolates
    // between them in equal sections. Only differing tenths survive in
    // merged_with_degree as separate extrusion paths, hence seam samples.
    fn split_edge(&self, edge: usize, a: Point, b: Point, width: i64, out: &mut Vec<Piece>) {
        let length = distance(a, b);
        let piece = |a: Point, along: u32, degree: f64| Piece {
            edge,
            along,
            a,
            degree,
        };
        if length < 2. * CUT {
            out.push(piece(a, 0, self.degree(a, b, width)));
            return;
        }
        // Each sampling count reduces to one cut of a cut length per end.
        let at = |from: Point, to: Point, t: f64| {
            let d = [to[0] - from[0], to[1] - from[1]];
            [
                from[0] + (d[0] as f64 * t) as i64,
                from[1] + (d[1] as f64 * t) as i64,
            ]
        };
        let start = at(a, b, CUT / length);
        let end = at(a, b, (length - CUT) / length);
        let (d1, d2) = (self.degree(a, start, width), self.degree(end, b, width));
        out.push(piece(a, 0, d1));
        let middle = distance(start, end);
        if middle < 2. * CUT || (d2 - d1).abs() < GAP {
            out.push(piece(start, 1, (d1 + d2) / 2.));
        } else {
            let count = ((middle / CUT) as i64).min(((d2 - d1).abs() / GAP / 0.6) as i64);
            let (gap, step) = (middle / count as f64, (d2 - d1) / count as f64);
            let mut from = start;
            for k in 1..count {
                let to = at(start, end, k as f64 * gap / middle);
                out.push(piece(from, k as u32, d1 + k as f64 * step));
                from = to;
            }
            out.push(piece(from, count as u32, d1 + count as f64 * step));
        }
        out.push(piece(end, u32::MAX, d2));
    }

    // get_mapped_degree on the unsigned distance from the first mask.
    fn degree(&self, a: Point, b: Point, width: i64) -> f64 {
        let mid = [((a[0] + b[0]) / 2) as f64, ((a[1] + b[1]) / 2) as f64];
        let boundary = self
            .bands
            .outline
            .local([a, b], width, self.bands.nozzle_um);
        let fraction = boundary.signed(mid).abs() / self.bands.span * 100.;
        if fraction >= 100. {
            MAX_DEGREE
        } else if fraction > 1e-2 {
            let hi = DEGREES.partition_point(|&x| x <= fraction);
            let t = (fraction - DEGREES[hi - 1]) / (DEGREES[hi] - DEGREES[hi - 1]);
            (1. - t) * (hi - 1) as f64 + t * hi as f64
        } else {
            0.
        }
    }
}

// OverhangDetector.hpp: cut_length, min_degree_gap_classic,
// non_uniform_degree_map and max_overhang_degree.
const CUT: f64 = 600. * SCALE as f64;
const GAP: f64 = 0.1;
const DEGREES: [f64; 6] = [0., 10., 25., 50., 75., 100.];
const MAX_DEGREE: f64 = 5.;

struct Piece {
    edge: usize,
    /// Order of the piece start along its source edge.
    along: u32,
    a: Point,
    degree: f64,
}

fn base_degree(d: f64) -> f64 {
    (((d / GAP) as i64) as f64 * GAP).min(MAX_DEGREE)
}

fn distance(a: Point, b: Point) -> f64 {
    ((b[0] - a[0]) as f64).hypot((b[1] - a[1]) as f64)
}

// Nonzero winding, as Clipper evaluates the masks for open paths.
fn winding(rings: &[Ring], [x, y]: [f64; 2]) -> i32 {
    let mut w = 0;
    for ring in rings {
        for [a, b] in geometry::edges(ring) {
            let (a, b) = ([a[0] as f64, a[1] as f64], [b[0] as f64, b[1] as f64]);
            let left = (b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1]);
            if a[1] <= y {
                if b[1] > y && left > 0. {
                    w += 1;
                }
            } else if b[1] <= y && left < 0. {
                w -= 1;
            }
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Wall, WallPaths, WallResolution, WallTransitions};
    use pipeline::Fingerprint;

    fn samples(points: Ring) -> WallSamples {
        WallSamples {
            paths: Artifact::new(WallPaths {
                loops: vec![Wall {
                    points,
                    width_um: 420,
                    depth: 0,
                }],
            }),
            detail: Artifact::default(),
            origin: [0; 2],
        }
    }

    fn openings(samples: &WallSamples, lower: FineRegions) -> crate::SeamGeometry {
        let sections = crossings(samples, Some(&Artifact::new(lower)), 400).unwrap();
        WallResolution {
            max_deviation_um: 12,
        }
        .seam_contours(samples, &WallTransitions::default(), &[vec![]], sections)
        .unwrap()
    }

    #[test]
    fn both_masks_split_the_closing_edge_and_replace_the_stale_midpoint_anchor() {
        let lower = vec![vec![[-4000, -3000], [4000, -3000], [4000, 0], [-4000, 0]]];
        let mut points = vec![
            [-1000, -500],
            [1000, -500],
            [1000, -300],
            [1000, 50],
            [1000, 500],
            [-1000, 500],
        ];
        for _ in 0..2 {
            let input = samples(points.clone());
            let before = Fingerprint::of(&input.paths);
            let wall = &input.paths.loops[0];
            let anchors = Bands::new(&lower, 420, 400).unwrap().boundaries(wall);
            assert!(anchors.iter().any(|&i| wall.points[i] == [1000, -300]));
            let geometry = openings(&input, FineRegions::from_regions(&lower));
            let out = &geometry.paths.loops[0].points;
            assert_eq!(geometry.crossings.len(), 4);
            for x in [-1000, 1000] {
                for y in [-169, 200] {
                    assert!(geometry.crossings.contains(&[x, y]));
                    assert!(out.contains(&[x, y]));
                }
            }
            assert!(!out.contains(&[1000, -300]));
            assert_eq!(geometry::twice_area(out), geometry::twice_area(&points));
            assert_eq!(before, Fingerprint::of(&input.paths));
            points.reverse();
        }
    }

    #[test]
    fn shallow_crossing_survives_equal_degrees_at_and_near_a_vertex() {
        let lower = vec![vec![[-4000, -3000], [4000, -3000], [4000, 0], [-4000, 0]]];
        let input = samples(vec![
            [-1000, -170],
            [0, -169],
            [1000, -168],
            [1000, 1200],
            [-1000, 1200],
        ]);
        let wall = &input.paths.loops[0];
        let anchors = Bands::new(&lower, 420, 400).unwrap().boundaries(wall);
        assert!(!anchors.contains(&1));
        let geometry = openings(&input, FineRegions::from_regions(&lower));
        assert!(geometry.paths.loops[0].points.contains(&[0, -169]));
        assert_eq!(
            geometry
                .crossings
                .iter()
                .filter(|&&p| p == [0, -169])
                .count(),
            1
        );
        // Both directed traversals must retain an end which rounds onto
        // an existing vertex from the interior of a vertical edge.
        let mut points = vec![
            [-1000, -500],
            [1000, -500],
            [1000, -169],
            [1000, 500],
            [-1000, 500],
        ];
        let fine = FinePolygons::new(&lower)
            .project(|[x, y]| [x, y + 40])
            .grid();
        for _ in 0..2 {
            let g = openings(&samples(points.clone()), fine.clone());
            assert!(g.crossings.contains(&[1000, -169]));
            assert_eq!(
                g.paths.loops[0]
                    .points
                    .iter()
                    .filter(|&&p| p == [1000, -169])
                    .count(),
                1
            );
            points.reverse();
        }
    }

    #[test]
    fn a_long_band_edge_samples_each_tenth_degree_of_its_smoothed_sections() {
        // The seated mask ends at y = -169 µm and the reach at 200 µm.
        // The top edge leaves the band 3.669 mm from its start, so a
        // 0.6 mm piece remains at either end of that fragment. Their
        // degrees (4.58 and 0.81) are interpolated over four sections.
        let lower = vec![vec![[-8000, -8000], [8000, -8000], [8000, 0], [-8000, 0]]];
        let input = samples(vec![
            [-3000, -1000],
            [3000, -1000],
            [3000, 190],
            [-3000, -400],
        ]);
        let geometry = openings(&input, FineRegions::from_regions(&lower));
        let out = &geometry.paths.loops[0].points;
        let (a, b): ([f64; 2], [f64; 2]) = ([3000., 190.], [-3000., -400.]);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let along: Vec<f64> = out
            .iter()
            .map(|p| p.map(|x| x as f64))
            .filter_map(|[x, y]| {
                let [u, v] = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
                let s = (x - a[0]) * u + (y - a[1]) * v;
                let off = ((x - a[0]) * v - (y - a[1]) * u).abs();
                (off <= 1. && s > 1. && s < length - 1.).then_some(s)
            })
            .collect();
        // Four sample cuts precede the mask crossing at 3668.6 µm. The end
        // piece shares the last section's tenth and adds no sample.
        let crossing = 359. / 590. * length;
        assert_eq!(along.len(), 5, "{out:?}");
        let middle = (crossing - 1200.) / 4.;
        for (k, s) in along[..4].iter().enumerate() {
            assert!((s - (600. + k as f64 * middle)).abs() <= 1.5, "{k}: {s}");
        }
        assert!((along[4] - crossing).abs() <= 1.5);
        assert!(geometry.crossings.contains(&[3000, -169]));
        assert!(out.contains(&[3000, 190]));
    }

    #[test]
    fn a_hole_makes_two_crossings_per_mask_along_one_source_edge() {
        let lower = FineRegions::from_regions(&[
            vec![[-6000, -4000], [6000, -4000], [6000, 4000], [-6000, 4000]],
            vec![[-1000, -1000], [-1000, 1000], [1000, 1000], [1000, -1000]],
        ]);
        let input = samples(vec![[-3000, 0], [3000, 0], [3000, 2000], [-3000, 2000]]);
        let out = openings(&input, lower);
        assert_eq!(
            out.crossings,
            vec![[-1169, 0], [-800, 0], [800, 0], [1169, 0]]
        );
        assert_eq!(out.paths.loops[0].points[1..5], out.crossings);
    }
}
