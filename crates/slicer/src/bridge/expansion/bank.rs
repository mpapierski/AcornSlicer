// SPDX-License-Identifier: AGPL-3.0-only
//! PrintObject.cpp 3504–3526. Clip the direction guides against the
//! original Classic vertices when they all survive the partition. Only
//! the angle vote sees this outline. Coverage still uses the classified
//! masks, including every extra vertex from a split.
use crate::{
    FillAreas, Point, Ring,
    geometry::{self, FinePolygons, FineRegions},
};
use pipeline::Result;
use std::collections::BTreeMap;

const SCALE: i64 = FinePolygons::UNITS_PER_UM;

fn projected(p: Point) -> Point {
    p.map(|x| (x as f64 / SCALE as f64).round() as i64)
}

// A split of an object-grid edge rounds each coordinate by at most
// half a unit. Check both the cell and the order along the original
// edge. Do not assign a nearby vertex to an unrelated contour.
fn subdivision(ring: &[Point], source: &[Point]) -> bool {
    let Some(start) = ring.iter().position(|&p| p == projected(source[0])) else {
        return false;
    };
    let mut points = ring.iter().cycle().skip(start + 1).take(ring.len());
    for [u, v] in geometry::edges(source) {
        let [a, b] = [u, v].map(projected);
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]].map(i128::from);
        let mut last = 0;
        loop {
            let Some(&p) = points.next() else {
                return false;
            };
            let t = i128::from(p[0] - a[0]) * dx + i128::from(p[1] - a[1]) * dy;
            if t <= last || 2 * geometry::cross(a, b, p).abs() > dx.abs() + dy.abs() {
                return false;
            }
            if p == b {
                break;
            }
            last = t;
        }
    }
    points.next().is_none()
}

fn restore(classic: &FineRegions, rings: &[&Ring]) -> Result<Option<FinePolygons>> {
    if rings.len() != classic.working_rings().len() || rings.is_empty() {
        return Ok(None);
    }
    let mut vertices = BTreeMap::new();
    let mut expected = BTreeMap::new();
    for source in classic.working_rings() {
        for &p in source {
            if vertices.insert(projected(p), p).is_some() {
                return Ok(None);
            }
        }
        expected.insert(projected(source[0]), source);
    }
    for ring in rings {
        let Some(source) = ring.iter().find_map(|p| expected.remove(p)) else {
            return Ok(None);
        };
        if !subdivision(ring, source) {
            return Ok(None);
        }
    }
    let lifted = FinePolygons::from_rings(rings.iter().copied())
        .project(|p| vertices.get(&projected(p)).copied().unwrap_or(p));
    // Reject a new intersection, collapsed hole or joined component on
    // the working grid. Preserve the partition's order for the offsets.
    if !lifted.preserves_boundaries()? {
        return Ok(None);
    }
    Ok(Some(lifted))
}

pub(super) fn for_vote(
    classic: &FineRegions,
    fill: &FillAreas,
    protected: &[Ring],
    deep: &FinePolygons,
    pitch: i64,
) -> Result<Option<FineRegions>> {
    let Some(internal) = &fill.internal else {
        return Ok(None);
    };
    let rings: Vec<_> = fill.sparse.iter().chain(internal.iter()).collect();
    let Some(restored) = restore(classic, &rings)? else {
        return Ok(None);
    };
    Ok(Some(
        restored
            .close()?
            .difference(&FinePolygons::new(protected))?
            .intersection(deep)?
            .grow(-(pitch as f64))?
            .grid(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lift_keeps_splits_and_holes_and_rejects_reassigned_material() {
        let outer = vec![[0, 0], [6000, 0], [6000, 5000], [0, 5000]];
        let hole = vec![[2000, 1000], [2000, 3000], [3000, 3000], [3000, 1000]];
        let source = FinePolygons::new(&[outer.clone(), hole.clone()])
            .project(|[x, y]| [x + 23, y + 9])
            .grid();
        let mut split = outer.clone();
        split.insert(1, [2500, 0]);
        split.rotate_left(2);
        let lifted = restore(&source, &[&hole, &split]).unwrap().unwrap().grid();
        let paths = lifted.working_rings();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].contains(&[600023, 9]));
        assert!(paths[0].contains(&[250000, 0]));
        assert!(paths[1].contains(&[200023, 100009]));
        assert!(restore(&source, &[&outer]).unwrap().is_none());
        let mut reversed = hole.clone();
        reversed.reverse();
        assert!(restore(&source, &[&outer, &reversed]).unwrap().is_none());
        split[4][1] += 1;
        assert!(restore(&source, &[&hole, &split]).unwrap().is_none());
        let backtrack = vec![
            [0, 0],
            [2000, 0],
            [1000, 0],
            [6000, 0],
            [6000, 5000],
            [0, 5000],
        ];
        assert!(restore(&source, &[&hole, &backtrack]).unwrap().is_none());
    }

    #[test]
    fn ambiguous_vertices_have_no_fine_lift() {
        let outer = vec![[0, 0], [1, 0], [6000, 0], [6000, 5000], [0, 5000]];
        let source = FinePolygons::new(std::slice::from_ref(&outer))
            .project(|[x, y]| [if x == 100 { 25 } else { x }, y])
            .grid();
        assert!(restore(&source, &[&outer]).unwrap().is_none());
    }
}
