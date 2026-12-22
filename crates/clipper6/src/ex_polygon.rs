// SPDX-License-Identifier: AGPL-3.0-only
//! Contours with holes: Bambu Studio v02.09.02.62, src/libslic3r/ExPolygon.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors).
use crate::bounding_box::BoundingBox;
use crate::clipper_utils::{diff_pl, intersection_pl, simplify_polygons, union_ex};
use crate::multi_point::{douglas_peucker_closed, has_duplicate_points as any_duplicate};
use crate::point::Point;
use crate::polygon::{
    Polygon, Polygons, remove_same_neighbor, remove_same_neighbor_all, remove_small, remove_sticks,
    remove_sticks_all,
};
use crate::polyline::{Polyline, Polylines};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ExPolygon {
    /// Counter-clockwise.
    pub contour: Polygon,
    /// Clockwise.
    pub holes: Polygons,
}

pub type ExPolygons = Vec<ExPolygon>;

impl From<Polygon> for ExPolygon {
    fn from(contour: Polygon) -> Self {
        Self {
            contour,
            holes: Vec::new(),
        }
    }
}

impl ExPolygon {
    /// The contour, then the holes.
    pub fn contours(&self) -> impl Iterator<Item = &Polygon> {
        std::iter::once(&self.contour).chain(&self.holes)
    }

    pub fn area(&self) -> f64 {
        self.holes
            .iter()
            .fold(self.contour.area(), |a, hole| a - -hole.area())
    }

    pub fn douglas_peucker(&mut self, tolerance: f64) {
        self.contour.douglas_peucker(tolerance);
        for hole in &mut self.holes {
            hole.douglas_peucker(tolerance);
        }
    }

    pub fn simplify_p(&self, tolerance: f64) -> Polygons {
        let simplified = |p: &Polygon| douglas_peucker_closed(&p.points, tolerance).into();
        let pp: Polygons = self.contours().map(simplified).collect();
        simplify_polygons(&pp, false)
    }

    pub fn simplify(&self, tolerance: f64) -> ExPolygons {
        union_ex(&self.simplify_p(tolerance))
    }

    /// Point test; `border_result` is the answer on the boundary of a contour or a hole.
    pub fn contains(&self, point: Point, border_result: bool) -> bool {
        self.contour.contains(point, border_result)
            && !self
                .holes
                .iter()
                .any(|hole| hole.contains(point, !border_result))
    }

    /// True if the whole polyline is inside.
    pub fn contains_polyline(&self, polyline: &Polyline) -> bool {
        // Studio discards the result of inflating the second box by 1.
        self.contour
            .bounding_box()
            .overlap(&polyline.bounding_box())
            && diff_pl(polyline, self).is_empty()
    }

    pub fn contains_polylines(&self, polylines: &[Polyline]) -> bool {
        diff_pl(polylines, self).is_empty()
    }

    /// Not commutative if the two only touch: a common vertical edge overlaps, a
    /// horizontal one does not.
    pub fn overlaps(&self, other: &ExPolygon) -> bool {
        if self.contour.points.is_empty() || other.contour.points.is_empty() {
            return false;
        }
        !intersection_pl(&to_polylines(std::slice::from_ref(other)), self).is_empty()
            || other.contains(self.contour.points[0], true)
    }

    /// The closest point of all the contours.
    pub fn point_projection(&self, point: Point) -> Point {
        if self.holes.is_empty() {
            return self.contour.point_projection(point);
        }
        let mut dist_min2 = f64::MAX;
        let mut closest = Point::default();
        for contour in self.contours() {
            let p = contour.point_projection(point);
            let d2 = (p - point).cast().squared_norm();
            if d2 < dist_min2 {
                dist_min2 = d2;
                closest = p;
            }
        }
        closest
    }
}

pub fn expolygons_simplify(expolys: &[ExPolygon], tolerance: f64) -> ExPolygons {
    expolys
        .iter()
        .flat_map(|exp| exp.simplify(tolerance))
        .collect()
}

/// `get_expolygons_area`, also the `area` of a list.
pub fn area(expolys: &[ExPolygon]) -> f64 {
    expolys.iter().fold(0.0, |s, p| s + p.area())
}

pub fn get_extents(expolygons: &[ExPolygon]) -> BoundingBox {
    let mut bbox = BoundingBox::default();
    for ex in expolygons {
        if !ex.contour.points.is_empty() {
            bbox.merge(&ex.contour.bounding_box());
        }
    }
    bbox
}

pub fn to_polygons(src: &[ExPolygon]) -> Polygons {
    src.iter().flat_map(ExPolygon::contours).cloned().collect()
}

pub fn to_polylines(src: &[ExPolygon]) -> Polylines {
    src.iter()
        .flat_map(ExPolygon::contours)
        .map(Polyline::from)
        .collect()
}

pub fn expolygons_contain(expolys: &[ExPolygon], pt: Point, border_result: bool) -> bool {
    expolys.iter().any(|ex| ex.contains(pt, border_result))
}

pub fn has_duplicate_points(expolys: &[ExPolygon]) -> bool {
    let contours = expolys.iter().flat_map(ExPolygon::contours);
    any_duplicate(contours.flat_map(|p| p.points.iter().copied()).collect())
}

pub fn remove_same_neighbor_ex(expolygons: &mut ExPolygons) -> bool {
    let (mut from_holes, mut from_contour) = (false, false);
    for ex in expolygons.iter_mut() {
        from_contour |= remove_same_neighbor(&mut ex.contour);
        from_holes |= remove_same_neighbor_all(&mut ex.holes);
    }
    if from_contour {
        expolygons.retain(|ex| ex.contour.points.len() > 2);
    }
    from_holes || from_contour
}

/// Leaves the holes alone if the contour had a stick, as Studio does.
pub fn remove_sticks_ex(poly: &mut ExPolygon) -> bool {
    remove_sticks(&mut poly.contour) || remove_sticks_all(&mut poly.holes)
}

pub fn remove_small_and_small_holes(expolygons: &mut ExPolygons, min_area: f64) -> bool {
    let mut modified = false;
    expolygons.retain_mut(|ex| {
        let keep = ex.area().abs() >= min_area;
        modified |= if keep {
            remove_small(&mut ex.holes, min_area)
        } else {
            true
        };
        keep
    });
    modified
}

/// Keeps the first of the largest contours. Studio dereferences null if no area is positive.
pub fn keep_largest_contour_only(polygons: &mut ExPolygons) {
    if polygons.len() > 1 {
        let (mut max_area, mut largest) = (0.0, None);
        for (i, p) in polygons.iter().enumerate() {
            let a = p.contour.area();
            if a > max_area {
                (max_area, largest) = (a, Some(i));
            }
        }
        let p = polygons.swap_remove(largest.expect("no contour of positive area"));
        polygons.clear();
        polygons.push(p);
    }
}
