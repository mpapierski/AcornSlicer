// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-28, of Bambu Studio v02.09.02.62's check whether objects can be printed one
//! after another (Prusa Research, Bambu Lab and contributors, AGPL-3.0):
//! `Print::sequential_print_clearance_valid` in Print.cpp.
//!
//! Studio slices no plate that fails it. It only asks this of two objects or more, and counts the
//! instances of one model as a single object. Here every object is one of its own, and the caller
//! sees to it that the last one is not higher than the printer. Skirts are missing, for which Studio
//! keeps the objects further apart.
use crate::scale;
use clipper6::{
    ApplySafetyOffset, BoundingBox, JoinType, Point, Polygon, SCALING_FACTOR, intersection, multi_point,
    offset_with,
};

/// `MAX_OUTER_NOZZLE_RADIUS`, in millimetres.
const NOZZLE_RADIUS: f64 = 4.;

/// How the parts of the printer that move with the nozzle, or above it, stand to its tip, in
/// millimetres.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    /// `extruder_clearance_max_radius`: of the head.
    pub head: f64,
    /// `nozzle_height`: below the head.
    pub nozzle: f64,
    /// `extruder_clearance_height_to_rod`
    pub rods: f64,
    /// `extruder_clearance_dist_to_rod`: in Y.
    pub rods_away: f64,
    /// `extruder_clearance_height_to_lid`
    pub lid: f64,
}

/// An object on the bed.
#[derive(Clone, Copy, Debug)]
pub struct Standing<'a> {
    /// `arrange::outline()`
    pub hull: &'a Polygon,
    /// From the origin of the mesh.
    pub offset: Point,
    /// Of the mesh above the bed, in millimetres, which `PrintObject::max_z()` has in units.
    pub height: f64,
    /// The size of the mesh in Z, which `PrintObject::height()` has in units.
    pub depth: f64,
}

impl Standing<'_> {
    /// The hull grown by a distance, where the object is.
    fn grown(&self, distance: f32) -> Polygon {
        let grown = offset_with(self.hull, distance, JoinType::Round, scale(0.1));
        self.placed(grown.into_iter().next().unwrap_or_default())
    }

    fn placed(&self, mut hull: Polygon) -> Polygon {
        multi_point::translate(&mut hull.points, self.offset);
        hull
    }

    /// Whether it is on one of the areas of `bed_exclude_area`. Studio keeps no distance from them.
    pub fn is_on(&self, areas: &[Polygon]) -> bool {
        !intersection(areas, &self.placed(self.hull.clone()), ApplySafetyOffset::No).is_empty()
    }
}

/// What a finished object can be hit by, while a later one is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Head,
    /// Or the lid, if no later object is next to it.
    Rods,
}

/// The places in the list of a finished object, and of a later one that it is in the way of. The
/// list is in the order in which they are printed. Of several objects near a later one Studio
/// names only the first. Here they are all.
pub fn hits(objects: &[Standing], reach: &Reach) -> Vec<(usize, usize, Hit)> {
    // `PrintObject()` multiplies the size, and divides the height. An object as high as the nozzle is
    // long can become a unit lower by that, and then counts as lower.
    let size = |o: &Standing| (o.depth * (1. / SCALING_FACTOR)) as i32;
    let top = |o: &Standing| scale(o.height) as i32;
    // `is_all_objects_are_short()`: then only the nozzle can hit one.
    let short = objects.iter().all(|o| f64::from(size(o)) < scale(reach.nozzle));
    let radius = if short { NOZZLE_RADIUS } else { reach.head };
    // Each object keeps half of it, and a little less, so that what Studio has arranged passes.
    let distance = (scale(0.5 * radius - 0.1) as f32).max(0.);
    let hulls: Vec<_> = objects.iter().map(|o| o.grown(distance)).collect();
    let mut hits = Vec::new();
    for (later, hull) in hulls.iter().enumerate() {
        for (finished, other) in hulls[..later].iter().enumerate() {
            if !intersection(other, hull, ApplySafetyOffset::No).is_empty() {
                hits.push((finished, later, Hit::Head));
            }
        }
    }
    // The rods are nearer to the nozzle than the end of the head.
    let nearer = scale(reach.rods_away * 0.5) - f64::from(distance);
    let bands: Vec<BoundingBox> = hulls.iter().map(|hull| hull.bounding_box().inflated(nearer)).collect();
    for (k, (object, band)) in objects.iter().zip(&bands).enumerate() {
        let beside = |other: &BoundingBox| band.max.y.min(other.max.y) - band.min.y.max(other.min.y) > 0;
        let next = k + 1;
        let (limit, later) = match bands[next..].iter().position(beside) {
            Some(i) => (reach.rods, next + i),
            None => (reach.lid, next),
        };
        if later < objects.len() && scale(limit) < f64::from(top(object)) {
            hits.push((k, later, Hit::Rods));
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Of the X1 Carbon.
    const REACH: Reach = Reach { head: 68., nozzle: 4.2, rods: 34., rods_away: 33., lid: 90. };

    /// Width, depth and height, and where the middle is.
    type Box = ([f64; 3], [f64; 2]);

    fn point(x: f64, y: f64) -> Point {
        Point { x: scale(x) as i32, y: scale(y) as i32 }
    }

    /// Around the middle.
    fn rectangle(x: f64, y: f64) -> Polygon {
        let [x, y] = [x / 2., y / 2.];
        Polygon { points: vec![point(-x, -y), point(x, -y), point(x, y), point(-x, y)] }
    }

    fn boxes<const N: usize>(boxes: [Box; N]) -> Vec<(usize, usize, Hit)> {
        hits_of(boxes, REACH)
    }

    fn hits_of<const N: usize>(boxes: [Box; N], reach: Reach) -> Vec<(usize, usize, Hit)> {
        let hulls = boxes.map(|([x, y, _], _): Box| rectangle(x, y));
        let objects: Vec<_> = std::iter::zip(&hulls, boxes)
            .map(|(hull, ([.., height], [x, y])): (_, Box)| {
                Standing { hull, offset: point(x, y), height, depth: height }
            })
            .collect();
        hits(&objects, &reach)
    }

    /// What Studio said of the same boxes, with 14 mm sides and 6 mm high unless it is the height
    /// that matters.
    #[test]
    fn studio_refuses_the_same_plates() {
        let cube = [14., 14., 6.];
        let two = |a, b| boxes([a, b]);
        let head = [(0, 1, Hit::Head)];
        let rods = [(0, 1, Hit::Rods)];
        // Along an axis the hulls keep 67.8 mm. Around a corner they are as far apart in a line.
        assert_eq!(two((cube, [60., 60.]), (cube, [141.79, 60.])), head);
        assert_eq!(two((cube, [60., 60.]), (cube, [141.81, 60.])), []);
        assert_eq!(two((cube, [60., 60.]), (cube, [120., 120.])), head);
        assert_eq!(two((cube, [60., 60.]), (cube, [135., 135.])), []);
        // The rods can hit what is higher, and next to a later object in Y.
        let high = |height| ([12., 12., height], [60., 60.]);
        assert_eq!(two(high(34.), (cube, [200., 60.])), []);
        assert_eq!(two(high(34.05), (cube, [200., 60.])), rods);
        assert_eq!(two(high(88.), (cube, [200., 60.])), rods);
        assert_eq!(two(high(88.), (cube, [60., 200.])), []);
        assert_eq!(two(high(90.5), (cube, [60., 200.])), rods);
        // Not the last one.
        assert_eq!(two((cube, [200., 60.]), high(200.)), []);
        assert_eq!(boxes([high(40.), (cube, [60., 200.]), (cube, [200., 60.])]), [(0, 2, Hit::Rods)]);
        // Only the nozzle reaches between objects that are all lower than it is long.
        let flat = [3., 3., 1.5];
        assert_eq!(two((flat, [100., 100.]), (flat, [108., 100.])), []);
        assert_eq!(two((flat, [100., 100.]), (flat, [106., 100.])), head);
        assert_eq!(two((flat, [100., 100.]), (cube, [150., 100.])), head);
        // What is as high as the nozzle is long still counts as lower, if its size in units ends
        // just below that.
        let with = |nozzle| hits_of([(cube, [60., 60.]), (cube, [80., 60.])], Reach { nozzle, ..REACH });
        assert_eq!(with(5.99), head);
        assert_eq!(with(6.), []);
        // Nothing may overlap, however small the head is.
        let beside = |x| hits_of([(cube, [60., 60.]), (cube, [x, 60.])], Reach { head: 0.1, ..REACH });
        assert_eq!(beside(73.95), head);
        assert_eq!(beside(74.), []);
    }

    #[test]
    fn a_hull_keeps_no_distance_from_an_excluded_area() {
        let corner = Polygon { points: vec![point(0., 0.), point(18., 0.), point(18., 28.), point(0., 28.)] };
        let hull = rectangle(10., 10.);
        let is_on = |x, y| {
            let object = Standing { hull: &hull, offset: point(x, y), height: 2., depth: 2. };
            object.is_on(std::slice::from_ref(&corner))
        };
        assert!(is_on(22.99, 10.) && is_on(22.99, 32.99));
        assert!(!is_on(23.01, 10.) && !is_on(22.99, 33.01));
        assert!(!Standing { hull: &hull, offset: point(5., 5.), height: 2., depth: 2. }.is_on(&[]));
    }
}
