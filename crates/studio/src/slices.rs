// SPDX-License-Identifier: AGPL-3.0-only
//! From slice loops to the islands of a layer: Bambu Studio v02.09.02.62,
//! src/libslic3r/{TriangleMeshSlicer,PrintObjectSlice,Layer}.cpp
//! (Prusa Research, Bambu Lab and contributors).
use crate::scale;
use clipper6::shortest_path::chain_points;
use clipper6::{BoundingBox, ExPolygon, ExPolygons, Point, PolyFillType, Polygon};
use clipper6::{offset_ex, offset2_ex, union_ex, union_ex_fill};

/// `remove_short_backtracks()` for one contour.
fn remove_short_backtracks(points: &mut Vec<Point>, max_length: i32, tolerance: i32) {
    const MAX_EDGES: usize = 8;
    let distance = |a: Point, b: Point| (b - a).cast().norm();
    'changed: while points.len() >= 4 {
        let n = points.len();
        for start in 0..n {
            let mut length = 0.;
            let mut previous = start;
            for edges in 1..=MAX_EDGES.min(n - 1) {
                let end = (start + edges) % n;
                length += distance(points[previous], points[end]);
                if length > f64::from(max_length) {
                    break;
                }
                if edges >= 2
                    && n - edges >= 3
                    && distance(points[start], points[end]) <= f64::from(tolerance)
                {
                    if start < end {
                        points.drain(start + 1..=end);
                    } else {
                        points.truncate(start + 1);
                        points.drain(..=end);
                    }
                    continue 'changed;
                }
                previous = end;
            }
        }
        return;
    }
}

/// `make_expolygons()` and the simplification in `slice_mesh_ex()` for the regular slicing
/// mode. `closing_radius` is in millimetres, `resolution` too and zero to keep every point.
pub fn close_loops(loops: &[Polygon], closing_radius: f32, resolution: f64) -> ExPolygons {
    let radius = scale(f64::from(closing_radius));
    let mut islands = union_ex_fill(loops, PolyFillType::NonZero);
    if radius > 0. {
        let max_length = (scale(0.002) as i32).min((radius * 0.05) as i32);
        if max_length > 0 {
            let tolerance = (scale(0.0001) as i32).min((max_length / 20).max(1));
            for island in &mut islands {
                remove_short_backtracks(&mut island.contour.points, max_length, tolerance);
                for hole in &mut island.holes {
                    remove_short_backtracks(&mut hole.points, max_length, tolerance);
                }
            }
        }
        islands = offset2_ex(&islands, radius as f32, -radius as f32);
    }
    let resolution = scale(resolution) as f32;
    if resolution != 0. {
        islands = islands.iter().flat_map(|island| island.simplify(f64::from(resolution))).collect();
    }
    islands
}

/// `Layer::make_slices()` for one region: the islands in the order of their visits.
pub fn chain_islands(islands: &ExPolygons) -> ExPolygons {
    let starts: Vec<_> = islands.iter().map(|island| island.contour.points[0]).collect();
    chain_points(&starts, None).into_iter().map(|i| islands[i].clone()).collect()
}

/// `chain_expolygons()`: the order of visits by the middles of the islands.
pub fn chain_order(islands: &[ExPolygon]) -> Vec<usize> {
    let middle = |i: &ExPolygon| BoundingBox::from_points(&i.contour.points).center();
    chain_points(&islands.iter().map(middle).collect::<Vec<_>>(), None)
}

/// What `fix_slicing_errors()` does to one layer near the bed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Repair {
    /// The layer stays as it is.
    Keep,
    /// The layer keeps its slices, but its outline is made again from them.
    Outline,
    /// The layer takes the slices of another one, unioned.
    CopyFrom(usize),
}

/// How many layers `fix_slicing_errors()` may repair, those that end below 1 mm. `print_z` is
/// in millimetres, from the bed up.
pub fn low_layers(print_z: &[f64]) -> usize {
    const REPLACED_BELOW: f64 = 1.;
    print_z.partition_point(|&z| z < REPLACED_BELOW)
}

/// `fix_slicing_errors()`: from the bed up, layers without room for a line of
/// `external_width` units take the slices of the first good layer above. Only the first `low`
/// ones do. The list ends with the first layer that needs no repair. A layer that stays empty
/// at the bottom is one that Studio deletes.
pub fn bottom_repairs<'a>(
    layers: impl IntoIterator<Item = &'a ExPolygons>,
    low: usize,
    external_width: i32,
) -> Vec<Repair> {
    let threshold = (f64::from(external_width) * 0.5) as i32;
    let has_room = |slices: &ExPolygons| {
        slices.iter().any(|island| !offset_ex(island, -threshold as f32).is_empty())
    };
    let mut bad = 0;
    let mut good = None;
    for slices in layers {
        if has_room(slices) {
            good = Some(bad);
            break;
        }
        bad += 1;
    }
    let repair = |i: usize| match good {
        _ if i >= low => Repair::Keep,
        // The search stops at a bad layer that is not low.
        Some(good) if bad <= low => Repair::CopyFrom(good),
        _ => Repair::Outline,
    };
    (0..bad).map(repair).collect()
}

/// The slices of a layer repaired with those of another.
pub fn replaced(donor: &ExPolygons) -> ExPolygons {
    union_ex(donor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::ExPolygon;

    fn ring(points: &[[i32; 2]]) -> Polygon {
        points.iter().map(|&[x, y]| Point { x, y }).collect::<Vec<_>>().into()
    }

    #[test]
    fn backtracks_are_removed_across_the_start_of_a_contour() {
        let base = ring(&[[0, 0], [2000, 0], [2000, 2000], [0, 2000]]).points;
        let mut cut = base.clone();
        cut.splice(1..1, [Point { x: 50, y: 50 }, Point { x: 8, y: 0 }]);
        for _ in 0..cut.len() {
            let mut points = cut.clone();
            remove_short_backtracks(&mut points, 200, 10);
            assert_eq!(points.len(), base.len());
            assert!(base.iter().all(|p| points.contains(p)));
            cut.rotate_left(1);
        }
        let mut long = base;
        long.splice(1..1, [Point { x: 100, y: 50 }, Point { x: 8, y: 0 }]);
        let original = long.clone();
        remove_short_backtracks(&mut long, 200, 10);
        assert_eq!(long, original);
    }

    #[test]
    fn closing_fills_a_narrow_slot_and_keeps_an_inside_out_body() {
        let slot = |x, w| ring(&[[x, 20000], [x, 80000], [x + w, 80000], [x + w, 20000]]);
        let outer = ring(&[[0, 0], [100_000, 0], [100_000, 100_000], [0, 100_000]]);
        let reversed = ring(&[[200_000, 0], [200_000, 50_000], [250_000, 50_000], [250_000, 0]]);
        let loops = [outer, slot(10000, 9000), slot(50000, 25000), reversed];
        let islands = close_loops(&loops, 0.049, 0.0025);
        let mut areas: Vec<_> = islands.iter().map(ExPolygon::area).collect();
        areas.sort_by(f64::total_cmp);
        assert_eq!(areas, [50_000. * 50_000., 100_000. * 100_000. - 25_000. * 60_000.]);
    }

    #[test]
    fn layers_without_room_for_a_line_take_the_first_good_one_above() {
        let square = |size| vec![ring(&[[0, 0], [size, 0], [size, size], [0, size]]).into()];
        let (thin, good) = (square(40_000), square(60_000));
        let repairs = |thin_layers: usize, height: f64| {
            let layers: Vec<_> = (0..thin_layers).map(|_| &thin).chain([&good, &thin]).collect();
            let heights: Vec<_> = (1..20).map(|i| f64::from(i) * height).collect();
            bottom_repairs(layers, low_layers(&heights), 50_000)
        };
        assert_eq!(repairs(0, 0.2), []);
        assert_eq!(repairs(2, 0.2), [Repair::CopyFrom(2); 2]);
        // The first layer at 1 mm may still donate, those above it do not.
        assert_eq!(repairs(4, 0.2), [Repair::CopyFrom(4); 4]);
        let [outline, keep] = [Repair::Outline, Repair::Keep];
        assert_eq!(repairs(5, 0.2), [outline, outline, outline, outline, keep]);
        assert_eq!(repairs(1, 1.2), [keep]);
        // Added up, ten layers of 0.1 mm stay below 1 mm.
        let sum = |top: &mut f64, height| {
            *top += height;
            Some(*top)
        };
        let heights: Vec<_> = [0.1; 12].into_iter().scan(0., sum).collect();
        assert_eq!(low_layers(&heights), 10);
    }
}
