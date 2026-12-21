// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PerimeterGenerator::generate_lower_polygons_series
//! and OverhangDetector::check_degree, get_mapped_degree, merged_with_degree.
//! Retain source cuts before fitting printable curves or simplifying the
//! external loops for aligned seams. Only later stages use deposited
//! material and choose feed rates.
use super::support::Outline;
use crate::{Regions, Segment, Wall, WallPaths, WallResolution, geometry, stages::path_bytes};
use pipeline::{Artifact, Result, Stage, Window};
use std::collections::{BTreeMap, btree_map::Entry};

/// Source vertices separating different geometric degrees of support.
/// Indices are in loop order, before either simplification or arc fitting.
#[derive(Default, Hash)]
pub struct WallTransitions {
    pub vertices: Vec<(usize, usize)>,
}

impl WallTransitions {
    pub(crate) fn for_wall(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        let start = self.vertices.partition_point(|(w, _)| *w < id);
        self.vertices[start..]
            .iter()
            .take_while(move |(w, _)| *w == id)
            .map(|&(_, i)| i)
    }
}

#[derive(Hash)]
pub(crate) struct Transitions {
    pub nozzle_um: u32,
}

impl Stage for Transitions {
    type Input = (Artifact<WallPaths>, Artifact<Window<Regions>>);
    type Output = WallTransitions;
    const NAME: &'static str = "Wall support transitions";

    fn settings(&self) -> String {
        format!(
            "Classic overhang boundaries · {:.2} mm nozzle",
            self.nozzle_um as f64 / 1000.
        )
    }

    fn run(&self, (walls, previous): &Self::Input) -> Result<WallTransitions> {
        let mut out = WallTransitions::default();
        let Some(lower) = previous.at(-1) else {
            return Ok(out);
        };
        let mut bands = BTreeMap::new();
        for (i, wall) in walls.loops.iter().enumerate() {
            if let Entry::Vacant(slot) = bands.entry(wall.width_um) {
                slot.insert(Bands::new(lower, wall.width_um, self.nozzle_um)?);
            }
            out.vertices.extend(
                bands[&wall.width_um]
                    .boundaries(wall)
                    .into_iter()
                    .map(|j| (i, j)),
            );
        }
        Ok(out)
    }

    fn bytes(out: &WallTransitions) -> usize {
        size_of::<WallTransitions>() + out.vertices.capacity() * size_of::<(usize, usize)>()
    }
}

#[derive(Hash)]
pub(crate) struct SeamContours {
    pub resolution: WallResolution,
    pub nozzle_um: u32,
}

mod sections;

impl Stage for SeamContours {
    type Input = (
        Artifact<(
            Artifact<crate::resolution::WallSamples>,
            Artifact<WallTransitions>,
        )>,
        Artifact<(
            Artifact<Vec<Vec<usize>>>,
            Artifact<Window<geometry::FineRegions>>,
        )>,
    );
    type Output = crate::SeamGeometry;
    const NAME: &'static str = "Seam contours";
    const VERSION: u32 = 6;

    fn settings(&self) -> String {
        format!(
            "Classic support crossings, degree cuts and arc boundaries · {:.2} mm nozzle · {:.3} mm resolution",
            self.nozzle_um as f64 / 1000.,
            self.resolution.max_deviation_um as f64 / 1000.
        )
    }

    fn run(&self, (samples, context): &Self::Input) -> Result<Self::Output> {
        let sections = sections::crossings(&samples.0, context.1.at(-1), self.nozzle_um)?;
        self.resolution
            .seam_contours(&samples.0, &samples.1, &context.0, sections)
    }

    fn bytes(out: &Self::Output) -> usize {
        size_of::<Self::Output>()
            + path_bytes(&out.paths)
            + out.detail.bytes()
            + out.crossings.capacity() * size_of::<crate::Point>()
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
        let (inner, outer) = Self::offsets(width_um, nozzle_um);
        let mask = geometry::offset_chain_nm(lower, &[(inner * 1000.).round() as i64])?;
        Ok(Self {
            outline: Outline::new(&mask),
            nozzle_um,
            span: outer - inner,
        })
    }

    fn offsets(width_um: i64, nozzle_um: u32) -> (f64, f64) {
        let half = width_um as f64 * 0.5;
        let outer = f64::from(nozzle_um) * 0.5;
        (-half + (half + outer) * 0.1, outer)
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
        self.changes(&wall.points, wall.width_um)
    }

    fn changes(&self, ring: &[crate::Point], width: i64) -> Vec<usize> {
        let mut last = self.degree([ring[ring.len() - 1], ring[0]], width);
        let mut out = Vec::new();
        for (i, edge) in geometry::edges(ring).enumerate() {
            let degree = self.degree(edge, width);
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
                .apply(&walls, None, |_, w| bands.boundaries(w))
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
