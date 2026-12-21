// SPDX-License-Identifier: AGPL-3.0-only
//! PerimeterGenerator::traverse_loops (Studio v02.09.02.62). Cut the
//! original perimeter at the lower layer's first and last support masks
//! before classifying individual edges and fitting each section. These
//! samples describe candidate openings, never extra print moves.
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
        // An old edge midpoint can be on the opposite side of the
        // boundary. Re-evaluate the fragments rather than copying the
        // original transition to one of the two ends of the edge.
        Ok(Some(SeamSection {
            changes: self.bands.changes(&points, width),
            points,
            crossings: anchors,
        }))
    }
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
