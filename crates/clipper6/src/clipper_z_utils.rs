// SPDX-License-Identifier: AGPL-3.0-only
//! Paths that carry the index of their source in Z: Bambu Studio v02.09.02.62,
//! src/libslic3r/ClipperZUtils.hpp (Prusa Research, Bambu Lab and contributors).
use crate::clipper::{Path, Paths};
use crate::ex_polygon::ExPolygon;
use crate::point::{IntPoint, Point, ZPoint};

/// Path at a given Z. If `open`, the first point is repeated at the end.
pub fn to_zpath(path: &[Point], z: i32, open: bool) -> Path<ZPoint> {
    let repeated = path.first().filter(|_| open);
    path.iter()
        .chain(repeated)
        .map(|p| ZPoint { x: p.x, y: p.y, z })
        .collect()
}

/// Contours and holes with Z counting the expolygons from `base_idx`, which is advanced.
pub fn expolygons_to_zpaths(src: &[ExPolygon], base_idx: &mut i32, open: bool) -> Paths<ZPoint> {
    let mut out = Paths::new();
    for expoly in src {
        out.extend(
            expoly
                .contours()
                .map(|p| to_zpath(&p.points, *base_idx, open)),
        );
        *base_idx += 1;
    }
    out
}

/// If `open`, the first point is repeated at the end.
pub fn from_zpath(path: &[ZPoint], open: bool) -> Path {
    let repeated = path.first().filter(|_| open);
    path.iter()
        .chain(repeated)
        .map(|p| Point { x: p.x, y: p.y })
        .collect()
}

/// `zpoint_lower`: lexicographic order.
pub fn zpoint_lower(l: &ZPoint, r: &ZPoint) -> bool {
    (l.x, l.y, l.z) < (r.x, r.y, r.z)
}

/// `ClipperZIntersectionVisitor`: an intersection of two sources gets a Z of -1 minus its
/// index into `intersections`, which holds the pairs of source Zs.
#[derive(Clone, Debug, Default)]
pub struct ClipperZIntersectionVisitor {
    pub intersections: Vec<(i32, i32)>,
}

impl ClipperZIntersectionVisitor {
    /// The callback for `Clipper::z_fill_function`.
    pub fn visit(
        &mut self,
        e1bot: &ZPoint,
        e1top: &ZPoint,
        e2bot: &ZPoint,
        e2top: &ZPoint,
        pt: &mut ZPoint,
    ) {
        let mut srcs = [e1bot.z, e1top.z, e2bot.z, e2top.z];
        srcs.sort_unstable();
        // The first Z different from the lowest one.
        if let Some(&other) = srcs.iter().find(|&&z| z != srcs[0]) {
            self.intersections.push((srcs[0], other));
            pt.set_z(-(self.intersections.len() as i32));
        } else {
            // A source contour that intersects itself.
            pt.set_z(srcs[0]);
        }
    }
}
