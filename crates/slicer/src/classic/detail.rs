// SPDX-License-Identifier: AGPL-3.0-only
//! Retain the fraction lost when a Classic wall centre is projected
//! from the section grid to the object grid. The projected contour
//! owns winding, the first vertex, and every support transition.
use super::{FinePolygons, FineRegions, Perimeters, Regions, Wall, geometry};
use crate::{Point, Ring};
use pipeline::Result;
use std::collections::BTreeMap;

const SCALE: i64 = FinePolygons::UNITS_PER_UM;
const _: () = assert!(SCALE / 2 <= i8::MAX as i64);

fn project(p: &Point) -> Point {
    p.map(|x| (x as f64 / SCALE as f64).round() as i64)
}

#[derive(Default, Clone, Hash)]
pub(crate) struct WallDetail {
    // One entry per wall, empty if the projection changed the contour.
    fractions: Vec<Vec<[i8; 2]>>,
}

impl WallDetail {
    pub(crate) fn bytes(&self) -> usize {
        self.fractions.capacity() * size_of::<Vec<[i8; 2]>>()
            + self
                .fractions
                .iter()
                .map(|f| f.capacity() * size_of::<[i8; 2]>())
                .sum::<usize>()
    }

    /// A simplified contour must preserve a bijection with the chosen
    /// section samples. If projection merged any, keep the grid contour.
    pub(crate) fn push_retained(&mut self, points: &[Point], source: &[Point]) {
        let retained = (points.len() == source.len())
            .then(|| fractions(points, source, 0))
            .flatten()
            .unwrap_or_default();
        self.fractions.push(retained);
    }

    pub(crate) fn restore(&self, index: usize, points: &[Point], origin: Point) -> Option<Ring> {
        let offsets = self.fractions.get(index)?;
        if offsets.is_empty() || offsets.len() != points.len() {
            return None;
        }
        Some(
            points
                .iter()
                .zip(offsets)
                .map(|(p, delta)| {
                    std::array::from_fn(|i| p[i] * SCALE + i64::from(delta[i]) - origin[i])
                })
                .collect(),
        )
    }
}

#[derive(Default)]
pub(super) struct WallScan {
    pub(super) loops: Vec<Wall>,
    pub(super) detail: WallDetail,
}

impl WallScan {
    pub(super) fn from_outer(outer: &Perimeters) -> Self {
        Self {
            loops: outer.walls.loops.clone(),
            detail: (*outer.wall_detail).clone(),
        }
    }

    pub(super) fn append(
        &mut self,
        paths: &Regions,
        centres: &FineRegions,
        depth: u8,
        width_um: i64,
    ) -> Result<()> {
        let mut sources = BTreeMap::new();
        for ring in centres.working_rings() {
            // A cyclic shift is harmless. A split, merge, coincident
            // opening or lost vertex requires the projected fit instead.
            let Some((at, first)) = ring.iter().map(project).enumerate().min_by_key(|&(_, p)| p)
            else {
                continue;
            };
            sources
                .entry((first, ring.len()))
                .and_modify(|r| *r = None)
                .or_insert(Some((ring, at)));
        }
        for points in geometry::scan_contours(paths)? {
            let (first, &minimum) = points.iter().enumerate().min_by_key(|(_, p)| *p).unwrap();
            let key = (minimum, points.len());
            let offsets = sources
                .get(&key)
                .copied()
                .flatten()
                .and_then(|(ring, at)| fractions(&points, ring, at + points.len() - first))
                .unwrap_or_default();
            self.detail.fractions.push(offsets);
            self.loops.push(Wall {
                depth,
                width_um,
                points,
            });
        }
        Ok(())
    }
}

fn fractions(points: &[Point], source: &[Point], offset: usize) -> Option<Vec<[i8; 2]>> {
    let n = points.len();
    points
        .iter()
        .enumerate()
        .map(|(i, point)| {
            let raw = source[(i + offset) % n];
            if project(&raw) != *point {
                return None;
            }
            Some(std::array::from_fn(|j| (raw[j] - point[j] * SCALE) as i8))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline::Artifact;

    fn samples(rings: &[Ring]) -> FineRegions {
        FinePolygons::new(rings)
            .project(|p| p.map(|x| x / SCALE))
            .grid()
    }

    fn scan(rings: &[Ring]) -> WallScan {
        let detail = samples(rings);
        let mut walls = WallScan::default();
        walls
            .append(&detail.polygons().into_regions().unwrap(), &detail, 0, 420)
            .unwrap();
        walls
    }

    #[test]
    fn both_windings_keep_the_original_sample_at_each_scanned_index() {
        let outer = vec![[-150, -125], [90011, -101], [90025, 80050], [-180, 79975]];
        let hole = vec![
            [30012, 30019],
            [30017, 40047],
            [39994, 40008],
            [39978, 30006],
        ];
        let mut rings = [outer, hole];
        let first = scan(&rings);
        assert_eq!(first.loops.len(), 2);
        for (i, w) in first.loops.iter().enumerate() {
            let origin = [7000, -8500];
            let recovered = first.detail.restore(i, &w.points, origin).unwrap();
            let raw: Ring = recovered
                .iter()
                .map(|p| [p[0] + origin[0], p[1] + origin[1]])
                .collect();
            assert!(rings.iter().any(|source| {
                source
                    .iter()
                    .cycle()
                    .take(source.len() * 2)
                    .copied()
                    .collect::<Vec<_>>()
                    .windows(raw.len())
                    .any(|s| s == raw)
            }));
            assert_eq!(raw.iter().map(project).collect::<Ring>(), w.points);
        }
        let fingerprint = Artifact::new(first.detail).fingerprint();
        rings[0].rotate_left(2);
        rings[1].rotate_right(1);
        assert_eq!(
            Artifact::new(scan(&rings).detail).fingerprint(),
            fingerprint
        );
        rings[0][0][0] += 1;
        let edited = scan(&rings);
        assert_eq!(edited.loops[0].points, first.loops[0].points);
        assert_eq!(edited.loops[1].points, first.loops[1].points);
        assert_ne!(Artifact::new(edited.detail).fingerprint(), fingerprint);
    }

    #[test]
    fn a_collapsed_wall_vertex_or_merged_loop_cannot_supply_a_partial_fit() {
        let flat = vec![[0, 0], [10000, 0], [10020, 20], [10000, 10000], [0, 10000]];
        let a = vec![[0, 0], [10000, 0], [10000, 10000], [0, 10000]];
        let b = vec![[10020, 0], [20000, 0], [20000, 10000], [10020, 10000]];
        for rings in [vec![flat], vec![a, b]] {
            let walls = scan(&rings);
            assert_eq!(walls.loops.len(), 1);
            assert!(
                walls
                    .detail
                    .restore(0, &walls.loops[0].points, [0; 2])
                    .is_none()
            );
        }
    }
}
