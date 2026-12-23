// SPDX-License-Identifier: AGPL-3.0-only
//! Automatic brim: Bambu Studio v02.09.02.62, src/libslic3r/Brim.cpp, with the volume groups
//! of PrintObjectSlice.cpp (Prusa Research, Bambu Lab and contributors).
use crate::{Flow, scale};
use clipper6::ex_polygon::get_extents;
use clipper6::point::{Vec2d, cross2};
use clipper6::polygon::to_polylines;
use clipper6::shortest_path::chain_points;
use clipper6::{
    BoundingBox, ExPolygon, ExPolygons, JoinType, Point, Polygon, Polygons, Polylines,
    SCALING_FACTOR, diff_ex, intersection_ex, offset_ex, offset_ex_with, offset_with, offset2_ex,
    union_both, union_ex, union_pt_chained_outside_in,
};

/// `SCALED_RESOLUTION`, both the arc tolerance and the simplification of the loops.
const RESOLUTION: f64 = 0.0125 / SCALING_FACTOR;

fn round_offset(src: &ExPolygons, delta: f32) -> ExPolygons {
    offset_ex_with(src, delta, JoinType::Round, RESOLUTION)
}

fn simplify(islands: &mut ExPolygons, tolerance: f64) {
    for island in islands {
        island.douglas_peucker(tolerance);
    }
}

fn overlap(a: &[ExPolygon], b: &[ExPolygon]) -> bool {
    a.iter().any(|a| b.iter().any(|b| a.overlaps(b)))
}

/// `groupingVolumes()` and `reGroupingLayerPolygons()` for an object of one volume: those of
/// its first-layer islands that belong to the volume. `slices` are the volume's own on the
/// first layer, or on the second if the first was repaired. `resolution` is the G-code's.
pub fn brimmed_islands(islands: &ExPolygons, slices: &ExPolygons, resolution: f64) -> ExPolygons {
    let resolution = scale(resolution);
    let reach = (0.05 / SCALING_FACTOR) as f32;
    let mut grown = slices.clone();
    simplify(&mut grown, resolution);
    let mut volume = offset_ex(&union_ex(&offset_ex(&grown, reach)), -reach);
    simplify(&mut volume, resolution);
    simplify(&mut volume, resolution);
    let belongs = |island: &&ExPolygon| {
        let mut island = (*island).clone();
        island.douglas_peucker(resolution);
        let area = island.area();
        area > 0.
            && diff_ex(&island, &volume, clipper6::ApplySafetyOffset::No)
                .iter()
                .fold(0., |sum, rest| sum + rest.area())
                < area
    };
    islands.iter().filter(belongs).cloned().collect()
}

struct Section {
    area: f64,
    centroid: Vec2d,
    moment: Vec2d,
}

/// `compSecondMoment(Polygon)`, about the axes.
fn polygon_moment(polygon: &Polygon) -> Option<Vec2d> {
    let mut polygon = polygon.clone();
    polygon.make_counter_clockwise();
    let points = &polygon.points;
    let mut moment = Vec2d::default();
    let mut p1 = points.last().filter(|_| points.len() >= 3)?.cast();
    for p in points {
        let p2 = p.cast();
        let a = cross2(p1, p2);
        let term = |u: f64, v: f64| v.mul_add(v, u.mul_add(u, u * v));
        let m = Vec2d::new(term(p1.y, p2.y), term(p1.x, p2.x)) * a;
        moment = moment + Vec2d::new(m.x / 12., m.y / 12.);
        p1 = p2;
    }
    Some(moment)
}

/// `compSecondMoment(ExPolygon)`, about its own centroid.
fn section(island: &ExPolygon) -> Option<Section> {
    let mut area = island.contour.area();
    let mut centroid = island.contour.centroid().cast() * area;
    let mut moment = polygon_moment(&island.contour)?;
    for hole in &island.holes {
        let a = hole.area();
        area += a;
        centroid = centroid + hole.centroid().cast() * a;
        if let Some(hole) = polygon_moment(hole) {
            moment = moment + Vec2d::new(-hole.x, -hole.y);
        }
    }
    let centroid = Vec2d::new(centroid.x / area, centroid.y / area);
    let squares = Vec2d::new(centroid.y * centroid.y, centroid.x * centroid.x);
    Some(Section { area, centroid, moment: moment - squares * area })
}

/// Second moments of area of all islands about their common centroid, in units^4.
fn second_moments(islands: &ExPolygons) -> Option<(f64, f64)> {
    let sections: Vec<_> = islands.iter().filter_map(section).collect();
    if sections.is_empty() {
        return None;
    }
    let mut total = 0.;
    let mut first = Vec2d::default();
    for s in &sections {
        total += s.area;
        first = first + s.centroid * s.area;
    }
    let centre = Vec2d::new(first.x / total, first.y / total);
    let [mut x, mut y] = [0.; 2];
    for s in &sections {
        let (dx, dy) = (s.centroid.x - centre.x, s.centroid.y - centre.y);
        x += (s.area * dy).mul_add(dy, s.moment.x);
        y += (s.area * dx).mul_add(dx, s.moment.y);
    }
    Some((x, y))
}

/// What limits the width of an automatic brim.
#[derive(Clone, Copy, Debug)]
pub struct AutoWidth {
    /// 1 for PLA, 2 for PETG, 0.5 for TPU.
    pub adhesion: f64,
    /// The fastest of the wall, infill, top surface and support speeds, in mm/s.
    pub max_speed: f64,
}

impl AutoWidth {
    /// `configBrimWidthByVolumeGroups()`, in millimetres. `height` is that of the volume.
    fn width(self, islands: &ExPolygons, height: f64) -> f64 {
        const S: f64 = SCALING_FACTOR;
        let (ixx, iyy) = second_moments(islands).unwrap_or((-1.0e30, -1.0e30));
        let [ixx, iyy] = [ixx, iyy].map(|i| i * S * S * S * S);
        let size = get_extents(islands).size().cast();
        let length = size.x.mul_add(size.x, size.y * size.y).sqrt() * S;
        let slenderness =
            (height / ixx * (size.y * S)).max(height / iyy * (size.x * S)) * height / 1920.;
        let width =
            self.adhesion * (slenderness * self.max_speed).clamp(0., 18.).min(1.5 * length);
        if width < 5. && width < 1.5 * length { 0. } else { width.min(18.) }
    }
}

/// One object with a brim.
#[derive(Clone, Debug)]
pub struct Object {
    /// `lslices` of its first layer.
    pub islands: ExPolygons,
    /// Those that get a brim, see `brimmed_islands()`.
    pub brimmed: ExPolygons,
    /// Height of its volume in millimetres.
    pub height: f64,
    /// Positions of its instances on the plate.
    pub shifts: Vec<Point>,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub auto: AutoWidth,
    /// Between the object and its brim, in millimetres.
    pub gap: f64,
    pub flow: Flow,
    /// Corners of the printable area in millimetres.
    pub bed: Vec<[f64; 2]>,
    /// Rectangles without a brim, four corners each.
    pub excluded: Vec<[f64; 2]>,
}

/// `Polygon::new_scale()`, which truncates.
fn new_scale(points: &[[f64; 2]]) -> Polygon {
    let scaled = |&[x, y]: &[f64; 2]| Point { x: scale(x) as i32, y: scale(y) as i32 };
    points.iter().map(scaled).collect::<Vec<_>>().into()
}

/// `Point(double, double)` for each corner, which rounds.
fn rounded(corners: &[[f64; 2]]) -> Polygon {
    let point = |corner: &[f64; 2]| {
        let [x, y] = corner.map(|mm| scale(mm).round_ties_even() as i32);
        Point { x, y }
    };
    corners.iter().map(point).collect::<Vec<_>>().into()
}

fn translated(islands: &ExPolygons, shift: Point) -> ExPolygons {
    let mut islands = islands.clone();
    for island in &mut islands {
        for ring in std::iter::once(&mut island.contour).chain(&mut island.holes) {
            clipper6::multi_point::translate(&mut ring.points, shift);
        }
    }
    islands
}

/// `objPrintVec`: the objects in the order of `chain_print_object_instances()`.
fn chained(objects: &[Object]) -> Vec<usize> {
    let places = objects.iter().enumerate().flat_map(|(i, o)| o.shifts.iter().map(move |&at| (i, at)));
    let (owners, shifts): (Vec<_>, Vec<_>) = places.unzip();
    let mut order = Vec::with_capacity(objects.len());
    for i in chain_points(&shifts, None) {
        if !order.contains(&owners[i]) {
            order.push(owners[i]);
        }
    }
    order
}

/// `outer_inner_brim_area()` for automatic brims of objects without rafts or supports. A brim
/// leaves out where one before it already is.
pub fn areas(objects: &[Object], settings: &Settings) -> Vec<ExPolygons> {
    let no = clipper6::ApplySafetyOffset::No;
    let spacing = settings.flow.scaled_spacing();
    let loop_width = spacing as f32;
    let loop_mm = f64::from(spacing) * SCALING_FACTOR;
    let gap = scale(settings.gap) as f32;
    let mut all = ExPolygons::new();
    let mut forbidden = ExPolygons::new();
    let mut object_islands = ExPolygons::new();
    let mut result = vec![ExPolygons::new(); objects.len()];
    for i in chained(objects) {
        let object = &objects[i];
        let holes: Polygons = object.islands.iter().flat_map(|i| i.holes.clone()).collect();
        let raw = settings.auto.width(&object.brimmed, object.height);
        let width = scale((raw / loop_mm / 2.).floor() * loop_mm * 2.) as f32;
        let mut area = ExPolygons::new();
        let mut keep_out = ExPolygons::new();
        for island in &object.brimmed {
            let size = island.contour.bounding_box().size();
            let limited = width.min(size.x.max(size.y) as f32);
            let limited = (limited / loop_width / 2.).floor() * loop_width * 2.;
            // Both boundaries are offset from the same polygon.
            let inner = offset_ex_with(&island.contour, gap, JoinType::Round, RESOLUTION);
            let ring = diff_ex(&round_offset(&inner, limited), &inner, no);
            let contour = std::slice::from_ref(&island.contour);
            let within =
                holes.iter().find(|&hole| diff_ex(contour, std::slice::from_ref(hole), no).is_empty());
            match within {
                Some(hole) => area.extend(intersection_ex(&ring, std::slice::from_ref(hole), no)),
                None => area.extend(ring),
            }
            let mut openings = island.holes.clone();
            for opening in &mut openings {
                opening.points.reverse();
            }
            let core = offset_ex(&openings, -scale(5.) as f32);
            keep_out.extend(diff_ex(&openings, &core, no));
        }
        let island = round_offset(&object.islands, gap);
        keep_out.extend(island.iter().cloned());
        let mut brim = ExPolygons::new();
        for &shift in &object.shifts {
            if !area.is_empty() {
                brim.extend(diff_ex(&translated(&area, shift), &all, no));
            }
            forbidden.extend(translated(&keep_out, shift));
            object_islands.extend(translated(&island, shift));
        }
        all.extend(brim.iter().cloned());
        result[i] = brim;
    }
    for corners in settings.excluded.as_chunks::<4>().0 {
        forbidden.push(rounded(corners).into());
    }
    forbidden = offset2_ex(&forbidden, loop_width, -loop_width);
    let bed = [new_scale(&settings.bed)];
    let margin = offset_with(&bed[..], scale(30.) as f32, JoinType::Round, RESOLUTION);
    forbidden.extend(diff_ex(&margin, &bed[..], no));
    for brim in &mut result {
        if !brim.is_empty() {
            *brim = diff_ex(&*brim, &forbidden, no);
        }
    }
    // Every piece has to touch an object or the brim of another one.
    for i in 0..result.len() {
        let others: ExPolygons =
            (0..result.len()).filter(|&j| j != i).flat_map(|j| result[j].clone()).collect();
        result[i].retain(|piece| {
            let grown = offset_ex_with(piece, (spacing * 2) as f32, JoinType::Round, RESOLUTION);
            overlap(&grown, &object_islands) || overlap(&grown, &others)
        });
    }
    result
}

/// `makeBrimInfill()`: the closed loops of one object's brim, outside in. The first point
/// is repeated at the end.
pub fn loops(area: &ExPolygons, flow: Flow) -> Polylines {
    let spacing = flow.scaled_spacing() as f32;
    let mut loops = Polygons::new();
    let mut islands = area.clone();
    simplify(&mut islands, RESOLUTION);
    islands = round_offset(&islands, -0.5 * spacing);
    while !islands.is_empty() {
        simplify(&mut islands, RESOLUTION);
        loops.extend(clipper6::ex_polygon::to_polygons(&islands));
        islands = round_offset(&islands, -1.3 * spacing);
        simplify(&mut islands, RESOLUTION);
        islands = round_offset(&islands, 0.3 * spacing);
    }
    to_polylines(&union_pt_chained_outside_in(&loops))
}

/// `m_first_layer_convex_hull`: around the contours of the first layer, which are on the plate,
/// and the areas of the brims, if brims are enabled.
pub fn first_layer_hull(islands: Polygons, brims: Option<&[ExPolygons]>) -> Polygon {
    let outlines = match brims {
        Some(areas) => {
            let to_polygons = |area: &ExPolygons| clipper6::ex_polygon::to_polygons(area);
            let mut areas: Polygons = areas.iter().flat_map(to_polygons).collect();
            for area in &mut areas {
                area.douglas_peucker(RESOLUTION);
            }
            union_both(&islands, &areas)
        }
        None => islands,
    };
    crate::arrange::convex_hull(outlines.into_iter().flat_map(|polygon| polygon.points).collect())
}

/// Bounds of an object's first layer with its brim, in plate coordinates.
pub fn bounds(object: &Object, area: &ExPolygons) -> BoundingBox {
    let mut bounds = BoundingBox::default();
    for &shift in &object.shifts {
        bounds.merge(&get_extents(&translated(&object.islands, shift)));
    }
    bounds.merge(&get_extents(area));
    bounds
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one in the middle comes last on the plate, but its brim comes second.
    #[test]
    fn brims_follow_the_chain_of_the_objects() {
        let post = |x| Object {
            islands: ExPolygons::new(),
            brimmed: ExPolygons::new(),
            height: 30.,
            shifts: vec![Point { x, y: 0 }],
        };
        assert_eq!(chained(&[post(0), post(200), post(100)]), [1, 2, 0]);
    }

    /// 18 mm are a little less than 1.8 million units before Studio rounds them.
    #[test]
    fn a_brim_ends_where_the_rounded_corner_of_an_excluded_area_does() {
        let rectangle = |x: f64, y: f64| vec![[0., 0.], [x, 0.], [x, y], [0., y]];
        let foot: ExPolygons = vec![rounded(&rectangle(8., 8.)).into()];
        let post = Object {
            islands: foot.clone(),
            brimmed: foot,
            height: 60.,
            shifts: vec![Point { x: 2_000_000, y: 1_000_000 }],
        };
        let settings = Settings {
            auto: AutoWidth { adhesion: 1., max_speed: 300. },
            gap: 0.1,
            flow: Flow::new(0.5, 0.2, 0.4),
            bed: rectangle(256., 256.),
            excluded: rectangle(18., 28.),
        };
        let brims = areas(&[post], &settings);
        assert_eq!(get_extents(&brims[0]).min.x, 1_800_000);
    }
}
