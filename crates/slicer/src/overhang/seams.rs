// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PerimeterGenerator::generate_lower_polygons_series
//! and OverhangDetector::check_degree, get_mapped_degree, merged_with_degree.
//! Preserve existing vertices at changes of Classic overhang degree before
//! simplifying the external loops used for seam selection. The printable
//! wall, its contact test and its feed classification remain independent.
use super::support::Outline;
use crate::{Regions, Segment, Wall, WallPaths, WallResolution, geometry, stages::path_bytes};
use pipeline::{Artifact, Result, Stage, Window};
use std::collections::{BTreeMap, btree_map::Entry};

#[derive(Hash)]
pub(crate) struct SeamContours {
    pub resolution: WallResolution,
    pub nozzle_um: u32,
}

impl Stage for SeamContours {
    type Input = (Artifact<WallPaths>, Artifact<Window<Regions>>);
    type Output = WallPaths;
    const NAME: &'static str = "Seam contours";

    fn settings(&self) -> String {
        format!(
            "Classic overhang boundaries · {:.3} mm resolution · {:.2} mm nozzle",
            self.resolution.max_deviation_um as f64 / 1000.,
            self.nozzle_um as f64 / 1000.
        )
    }

    fn run(&self, (walls, previous): &Self::Input) -> Result<WallPaths> {
        let Some(lower) = previous.at(-1) else {
            return self.resolution.run(walls);
        };
        let mut bands = BTreeMap::new();
        for wall in walls.loops.iter().filter(|w| w.depth == 0) {
            if let Entry::Vacant(slot) = bands.entry(wall.width_um) {
                slot.insert(Bands::new(lower, wall.width_um, self.nozzle_um)?);
            }
        }
        self.resolution.apply(walls, None, |w| {
            if w.depth == 0 {
                bands[&w.width_um].boundaries(w)
            } else {
                Vec::new()
            }
        })
    }

    fn bytes(out: &WallPaths) -> usize {
        path_bytes(out)
    }
}

struct Bands {
    outline: Outline,
    nozzle_um: u32,
    span: f64,
}

impl Bands {
    fn new(lower: &Regions, width_um: i64, nozzle_um: u32) -> Result<Self> {
        if width_um <= 0 || nozzle_um == 0 {
            return Err("Expected positive width and nozzle for seam contours".into());
        }
        // Six sampling levels. The first is half a step from a completely
        // seated bead and the last is a nozzle radius beyond the outline.
        let half = width_um as f64 * 0.5;
        let outer = f64::from(nozzle_um) * 0.5;
        let inner = -half + (half + outer) * 0.1;
        let mask = geometry::offset_chain_nm(lower, &[(inner * 1000.).round() as i64])?;
        Ok(Self {
            outline: Outline::new(&mask),
            nozzle_um,
            span: outer - inner,
        })
    }

    // Classic uses the midpoint of each source edge in a multi-edge
    // overhang and joins consecutive sections in the same tenth-degree.
    // Mid-edge splits remain the job of the printable wall bands.
    fn degree(&self, edge: Segment, width: i64) -> u8 {
        const STEPS: [f64; 6] = [0., 10., 25., 50., 75., 100.];
        let mid = std::array::from_fn(|i| (edge[0][i] + edge[1][i]) as f64 * 0.5);
        let distance = self.outline.local(edge, width, self.nozzle_um).signed(mid);
        let fraction = 100. * distance / self.span;
        if fraction <= 0. {
            return 0;
        }
        if fraction >= 100. {
            return 50;
        }
        let i = STEPS.partition_point(|&x| x <= fraction) - 1;
        let t = (fraction - STEPS[i]) / (STEPS[i + 1] - STEPS[i]);
        ((i as f64 + t) * 10.) as u8
    }

    fn boundaries(&self, wall: &Wall) -> Vec<usize> {
        let ring = &wall.points;
        let mut last = self.degree([ring[ring.len() - 1], ring[0]], wall.width_um);
        let mut out = Vec::new();
        for (i, edge) in geometry::edges(ring).enumerate() {
            let degree = self.degree(edge, wall.width_um);
            if degree != last {
                out.push(i);
            }
            last = degree;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degree_transitions_keep_the_source_vertex_through_simplification() {
        let lower = vec![vec![[0, 0], [8000, 0], [8000, 5000], [0, 5000]]];
        let bands = Bands::new(&lower, 420, 400).unwrap();
        let resolution = WallResolution {
            max_deviation_um: 12,
        };
        // The intermediate vertex is five microns from the line but the
        // adjacent edges have different amounts of material underneath.
        let mut points = vec![
            [1000, 1000],
            [7000, 1000],
            [7000, 5200],
            [4000, 4905],
            [1000, 4600],
        ];
        for _ in 0..2 {
            let walls = WallPaths {
                loops: vec![Wall {
                    points: points.clone(),
                    depth: 0,
                    width_um: 420,
                }],
            };
            let plain = resolution.run(&walls).unwrap();
            assert!(!plain.loops[0].points.contains(&[4000, 4905]));
            let detailed = resolution
                .apply(&walls, None, |w| bands.boundaries(w))
                .unwrap();
            assert_eq!(detailed.loops[0].points, points);
            points.reverse();
        }
    }

    #[test]
    fn inset_preserves_holes_and_matches_opposite_traversals() {
        let lower = vec![
            vec![[0, 0], [8000, 0], [8000, 5000], [0, 5000]],
            vec![[2500, 1000], [2500, 4000], [5500, 4000], [5500, 1000]],
        ];
        let bands = Bands::new(&lower, 420, 400).unwrap();
        let degree = |x| bands.degree([[x, 2000], [x, 3000]], 420);
        assert_eq!(degree(2100), 0);
        assert!(degree(2400) > 0 && degree(2400) < degree(2600));
        assert_eq!(
            degree(2600),
            bands.degree([[2600, 3000], [2600, 2000]], 420)
        );
        assert_eq!(degree(2900), 50);
    }
}
