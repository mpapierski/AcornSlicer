// SPDX-License-Identifier: AGPL-3.0-only
//! Narrow solid areas along their outline: Bambu Studio v02.09.02.62,
//! src/libslic3r/Fill/FillConcentricInternal.cpp (Prusa Research, Bambu Lab and
//! contributors).
use super::Area;
use crate::arachne::{self, ExtrusionLine, Params};
use crate::extrusion::Collection;
use crate::flow::TooNarrow;
use crate::scale;
use crate::thick::{ThickPolyline, variable_width};
use clipper6::shortest_path::chain_points;
use clipper6::{ExPolygon, Point, ex_polygon};

/// `LOOP_CLIPPING_LENGTH_OVER_NOZZLE_DIAMETER`.
const LOOP_CLIPPING: f64 = 0.15;

/// Lines of varying width that fill `area` from its outline inwards.
pub(super) fn lines(island: &ExPolygon, area: &Area) -> Vec<ExtrusionLine> {
    let spacing = area.flow.scaled_spacing();
    let size = island.contour.bounding_box().size();
    let insets = size.x.max(size.y) / spacing + 1;
    let outline = ex_polygon::to_polygons(std::slice::from_ref(island));
    let params = Params::of_nozzle(area.flow.nozzle);
    arachne::tool_paths(&outline, spacing, insets, area.flow.height, &params)
        .into_iter()
        .flatten()
        .collect()
}

/// `loop_clipping`: how much of the end of a line is left out.
pub(super) fn clipping(area: &Area) -> f64 {
    f64::from((scale(area.flow.nozzle.into()) * LOOP_CLIPPING) as i32)
}

/// Starts a closed line at the point closest to the centre of the object.
fn start_near_center(line: &mut ThickPolyline) {
    let points = &mut line.line.points;
    points.pop();
    if let Some(nearest) = Point::default().nearest_point_index(points) {
        points.rotate_left(nearest);
        line.width.rotate_left(2 * nearest);
        points.push(points[0]);
    }
}

pub(super) fn fill(islands: &[ExPolygon], area: &Area) -> Result<Option<Collection>, TooNarrow> {
    let mut out: Vec<ThickPolyline> = Vec::new();
    for island in islands {
        for line in lines(island, area) {
            let mut thick = line.to_thick_polyline();
            let same_width = thick.width.first() == thick.width.last();
            if line.is_closed && same_width && thick.first_point() == thick.last_point() {
                start_near_center(&mut thick);
            }
            thick.line.clip_end(clipping(area));
            if thick.line.points.len() >= 2 {
                out.push(thick);
            }
        }
        let starts: Vec<_> = out.iter().map(ThickPolyline::first_point).collect();
        out = chain_points(&starts, None).into_iter().map(|i| out[i].clone()).collect();
    }
    if out.is_empty() {
        return Ok(None);
    }
    let entities = variable_width(&out, area.role, &area.flow.with_spacing(area.spacing as f32)?);
    Ok((!entities.is_empty()).then_some(Collection { entities, no_sort: true }))
}
