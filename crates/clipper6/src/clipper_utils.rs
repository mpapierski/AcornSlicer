// SPDX-License-Identifier: AGPL-3.0-only
//! Boolean and offset operations on Studio's polygon types: Bambu Studio v02.09.02.62,
//! src/libslic3r/ClipperUtils.{hpp,cpp} (Prusa Research, Bambu Lab and contributors).
//!
//! Offsets take a `float` delta in scaled units like the C++ and use `DefaultJoinType` and
//! `DefaultMiterLimit`; the `_with` variants take both. C++ overloads that differ by more
//! than the types of their arguments have distinct names here.
use crate::bounding_box::BoundingBox;
use crate::clipper::{
    ClipType, Clipper, Path, Paths, PolyFillType, PolyType, orientation, reverse_paths,
};
use crate::ex_polygon::{ExPolygon, ExPolygons};
use crate::line::{Line, Lines};
use crate::offset::{ClipperOffset, EndType, JoinType, outer_rectangle};
use crate::point::{IntPoint, Point, SCALED_EPSILON, Vec2d, cross2};
use crate::polygon::{self, Polygon, Polygons};
use crate::polyline::{Polyline, Polylines};
use crate::polytree::PolyTree;
use crate::shortest_path::chain_points;

pub const CLIPPER_SAFETY_OFFSET: f32 = 10.0;
pub const DEFAULT_JOIN_TYPE: JoinType = JoinType::Miter;
pub const DEFAULT_MITER_LIMIT: f64 = 3.0;
pub const DEFAULT_END_TYPE: EndType = EndType::OpenButt;
pub const DEFAULT_LINE_JOIN_TYPE: JoinType = JoinType::Square;
/// Ignored for square joins.
pub const DEFAULT_LINE_MITER_LIMIT: f64 = 0.0;
/// Decimation of an offset contour relative to the offset distance.
pub const CLIPPER_OFFSET_SHORTEST_EDGE_FACTOR: f64 = 0.005;
/// Default of the `variable_offset_*` functions.
pub const DEFAULT_VARIABLE_OFFSET_MITER_LIMIT: f64 = 2.0;

/// Whether to grow the clip polygons, never the subject, by `CLIPPER_SAFETY_OFFSET`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplySafetyOffset {
    No,
    Yes,
}

/// The providers of `ClipperUtils`: contours in container order, each one before its holes.
pub trait PathsProvider {
    fn paths(&self) -> Vec<&[Point]>;
}

/// `EmptyPathsProvider`.
pub struct EmptyPaths;

impl PathsProvider for EmptyPaths {
    fn paths(&self) -> Vec<&[Point]> {
        Vec::new()
    }
}

impl PathsProvider for Polygon {
    fn paths(&self) -> Vec<&[Point]> {
        vec![&self.points]
    }
}

impl PathsProvider for Polyline {
    fn paths(&self) -> Vec<&[Point]> {
        vec![&self.points]
    }
}

impl PathsProvider for ExPolygon {
    fn paths(&self) -> Vec<&[Point]> {
        self.contours().map(|p| &p.points[..]).collect()
    }
}

impl PathsProvider for Path {
    fn paths(&self) -> Vec<&[Point]> {
        vec![self]
    }
}

impl<T: PathsProvider + ?Sized> PathsProvider for &T {
    fn paths(&self) -> Vec<&[Point]> {
        (**self).paths()
    }
}

macro_rules! provider_lists {
    ($($t:ty),*) => {$(
        impl PathsProvider for [$t] {
            fn paths(&self) -> Vec<&[Point]> {
                self.iter().flat_map(PathsProvider::paths).collect()
            }
        }

        impl PathsProvider for Vec<$t> {
            fn paths(&self) -> Vec<&[Point]> {
                self[..].paths()
            }
        }
    )*};
}
provider_lists!(Polygon, Polyline, ExPolygon, Path, &ExPolygon);

impl<T, const N: usize> PathsProvider for [T; N]
where
    [T]: PathsProvider,
{
    fn paths(&self) -> Vec<&[Point]> {
        self[..].paths()
    }
}

pub fn to_polygons(paths: Paths) -> Polygons {
    paths.into_iter().map(Polygon::from).collect()
}

/// Sides of the box on which a point lies outside.
fn outcode<P: IntPoint>(bbox: &BoundingBox, p: &P) -> u8 {
    u8::from(p.x() < bbox.min.x)
        | u8::from(p.x() > bbox.max.x) << 1
        | u8::from(p.y() > bbox.max.y) << 2
        | u8::from(p.y() < bbox.min.y) << 3
}

/// Drops the points that cannot matter for clipping a subject inside `bbox`: those outside
/// at the same side as the previous and next one.
pub fn clip_clipper_polygon_with_subject_bbox<P: IntPoint>(
    src: &[P],
    bbox: &BoundingBox,
    get_entire_polygons: bool,
) -> Vec<P> {
    let mut out = Vec::new();
    let cnt = src.len();
    if cnt < 3 {
        return out;
    }
    let mut sides_prev = outcode(bbox, &src[cnt - 1]);
    let mut sides_this = outcode(bbox, &src[0]);
    for i in 0..cnt - 1 {
        let sides_next = outcode(bbox, &src[i + 1]);
        if sides_this == 0 || sides_prev & sides_this & sides_next == 0 {
            out.push(src[i]);
            sides_prev = sides_this;
        }
        sides_this = sides_next;
    }
    if !out.is_empty() {
        if get_entire_polygons {
            out = src.to_vec();
        } else if sides_this == 0 || sides_prev & sides_this & outcode(bbox, &out[0]) == 0 {
            out.push(src[cnt - 1]);
        }
    }
    out
}

/// Polygons or expolygons clipped by the box one contour at a time, without empty ones.
pub fn clip_clipper_polygons_with_subject_bbox(
    src: &(impl PathsProvider + ?Sized),
    bbox: &BoundingBox,
    get_entire_polygons: bool,
) -> Polygons {
    let clip = |path| clip_clipper_polygon_with_subject_bbox(path, bbox, get_entire_polygons);
    let clipped = src.paths().into_iter().map(clip);
    clipped
        .filter(|p| !p.is_empty())
        .map(Polygon::from)
        .collect()
}

/// `PolyTreeToExPolygons`: an outer contour comes before the ones nested in its holes.
pub fn poly_tree_to_ex_polygons(mut polytree: PolyTree) -> ExPolygons {
    let mut out = ExPolygons::new();
    // An outer contour is emitted when popped, then come the ones in its first hole.
    let mut stack: Vec<usize> = polytree.childs().iter().rev().copied().collect();
    while let Some(outer) = stack.pop() {
        let contour = std::mem::take(&mut polytree.nodes[outer].contour);
        let holes = std::mem::take(&mut polytree.nodes[outer].childs);
        for &hole in holes.iter().rev() {
            stack.extend(polytree.nodes[hole].childs.iter().rev());
        }
        let take = |hole: usize| std::mem::take(&mut polytree.nodes[hole].contour).into();
        out.push(ExPolygon {
            contour: contour.into(),
            holes: holes.into_iter().map(take).collect(),
        });
    }
    out
}

/// `PolyTreeToPolylines`: every contour, depth first.
pub fn poly_tree_to_polylines(polytree: PolyTree) -> Polylines {
    polytree
        .to_paths()
        .into_iter()
        .map(Polyline::from)
        .collect()
}

fn clipper_offset(delta: f32, join_type: JoinType, miter_limit: f64) -> ClipperOffset {
    let mut co = ClipperOffset::default();
    if join_type == JoinType::Round {
        co.arc_tolerance = miter_limit;
    } else {
        co.miter_limit = miter_limit;
    }
    co.shortest_edge_length = (f64::from(delta) * CLIPPER_OFFSET_SHORTEST_EDGE_FACTOR).abs();
    co
}

/// Offsets counter-clockwise contours outside and clockwise ones inside, one by one,
/// without a union of the results.
fn raw_offset(
    paths: &(impl PathsProvider + ?Sized),
    offset: f32,
    join_type: JoinType,
    miter_limit: f64,
    end_type: EndType,
) -> Paths {
    let mut co = clipper_offset(offset, join_type, miter_limit);
    let mut out = Paths::new();
    for path in paths.paths() {
        co.clear();
        // Execute turns a contour counter-clockwise first, hence the sign of the offset.
        co.add_path(path, join_type, end_type);
        let ccw = end_type != EndType::ClosedPolygon || orientation(path);
        let mut out_this = Paths::new();
        co.execute(&mut out_this, f64::from(if ccw { offset } else { -offset }));
        if !ccw {
            reverse_paths(&mut out_this);
        }
        out.append(&mut out_this);
    }
    out
}

fn raw_offset_closed(
    paths: &(impl PathsProvider + ?Sized),
    offset: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Paths {
    raw_offset(
        paths,
        offset,
        join_type,
        miter_limit,
        EndType::ClosedPolygon,
    )
}

/// Offset outside by 10 units, one by one.
fn safety_offset(paths: &(impl PathsProvider + ?Sized)) -> Paths {
    raw_offset_closed(
        paths,
        CLIPPER_SAFETY_OFFSET,
        DEFAULT_JOIN_TYPE,
        DEFAULT_MITER_LIMIT,
    )
}

/// Output of a Clipper operation: `Paths` or `PolyTree`.
trait Solution: Default {
    fn execute(clipper: &mut Clipper, clip_type: ClipType, fill_type: PolyFillType) -> Self;
    fn remove_outermost_polygon(&mut self);
}

impl Solution for Paths {
    fn execute(clipper: &mut Clipper, clip_type: ClipType, fill_type: PolyFillType) -> Self {
        let mut out = Self::default();
        clipper.execute(clip_type, &mut out, fill_type, fill_type);
        out
    }

    fn remove_outermost_polygon(&mut self) {
        if !self.is_empty() {
            self.remove(0);
        }
    }
}

impl Solution for PolyTree {
    fn execute(clipper: &mut Clipper, clip_type: ClipType, fill_type: PolyFillType) -> Self {
        let mut out = Self::default();
        clipper.execute_tree(clip_type, &mut out, fill_type, fill_type);
        out
    }

    fn remove_outermost_polygon(&mut self) {
        PolyTree::remove_outermost_polygon(self);
    }
}

fn clipper_do<R: Solution>(
    clip_type: ClipType,
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    fill_type: PolyFillType,
) -> R {
    let mut clipper = Clipper::new();
    clipper.add_paths(subject.paths(), PolyType::Subject, true);
    clipper.add_paths(clip.paths(), PolyType::Clip, true);
    R::execute(&mut clipper, clip_type, fill_type)
}

fn clipper_union<R: Solution>(
    subject: &(impl PathsProvider + ?Sized),
    fill_type: PolyFillType,
) -> R {
    clipper_do(ClipType::Union, subject, &EmptyPaths, fill_type)
}

/// `ClipperPaths_to_Slic3rExPolygons`.
pub fn clipper_paths_to_ex_polygons(input: &Paths, do_union: bool) -> ExPolygons {
    let fill_type = if do_union {
        PolyFillType::NonZero
    } else {
        PolyFillType::EvenOdd
    };
    poly_tree_to_ex_polygons(clipper_union(input, fill_type))
}

fn expand_paths<R: Solution>(
    paths: &(impl PathsProvider + ?Sized),
    offset: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> R {
    clipper_union(
        &raw_offset_closed(paths, offset, join_type, miter_limit),
        PolyFillType::NonZero,
    )
}

fn shrink_paths<R: Solution>(
    paths: &(impl PathsProvider + ?Sized),
    offset: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> R {
    let raw = raw_offset_closed(paths, -offset, join_type, miter_limit);
    if raw.is_empty() {
        return R::default();
    }
    let mut clipper = Clipper::new();
    clipper.add_paths(raw.paths(), PolyType::Subject, true);
    let outer = outer_rectangle(clipper.get_bounds());
    clipper.add_path(&outer, PolyType::Subject, true);
    clipper.reverse_solution(true);
    let mut out = R::execute(&mut clipper, ClipType::Union, PolyFillType::Negative);
    out.remove_outermost_polygon();
    out
}

fn offset_paths<R: Solution>(
    paths: &(impl PathsProvider + ?Sized),
    offset: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> R {
    if offset > 0.0 {
        expand_paths(paths, offset, join_type, miter_limit)
    } else {
        shrink_paths(paths, -offset, join_type, miter_limit)
    }
}

/// Appends the offset expolygon to `out`. False if nothing remained of it.
fn offset_expolygon_inner(
    expoly: &ExPolygon,
    delta: f32,
    join_type: JoinType,
    miter_limit: f64,
    out: &mut Paths,
) -> bool {
    let offset_contour = |contour: &Polygon, delta: f32| {
        let mut co = clipper_offset(delta, join_type, miter_limit);
        co.add_path(&contour.points, join_type, EndType::ClosedPolygon);
        let mut out = Paths::new();
        co.execute(&mut out, f64::from(delta));
        out
    };
    let mut contours = offset_contour(&expoly.contour, delta);
    if contours.is_empty() {
        return false;
    }
    // The holes come out counter-clockwise.
    let mut holes = Paths::new();
    for hole in &expoly.holes {
        holes.append(&mut offset_contour(hole, -delta));
    }
    if holes.is_empty() {
        out.append(&mut contours);
    } else if delta < 0.0 {
        // The holes may intersect the contour now.
        let mut output: Paths = clipper_do(
            ClipType::Difference,
            &contours,
            &holes,
            PolyFillType::NonZero,
        );
        if output.is_empty() {
            return false;
        }
        out.append(&mut output);
    } else {
        out.append(&mut contours);
        reverse_paths(&mut holes);
        out.append(&mut holes);
    }
    true
}

/// Offsets one by one and counts the ones that remained.
fn expolygons_offset_raw<'a>(
    expolygons: impl IntoIterator<Item = &'a ExPolygon>,
    delta: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> (Paths, usize) {
    let mut output = Paths::new();
    let mut collected = 0;
    for expoly in expolygons {
        let ok = offset_expolygon_inner(expoly, delta, join_type, miter_limit, &mut output);
        collected += usize::from(ok);
    }
    (output, collected)
}

/// Unites the result only if growing expolygons may have met.
fn expolygons_offset<'a>(
    expolygons: impl IntoIterator<Item = &'a ExPolygon>,
    delta: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Paths {
    let (output, collected) = expolygons_offset_raw(expolygons, delta, join_type, miter_limit);
    if collected > 1 && delta > 0.0 {
        clipper_union(&output, PolyFillType::NonZero)
    } else {
        output
    }
}

/// The overloads of `offset` and `offset_ex` for closed contours. They are different
/// algorithms: only lists of polygons go through `offset_paths`.
pub trait Offset {
    fn offset_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> Polygons;
    fn offset_ex_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> ExPolygons;
}

impl Offset for Polygon {
    /// Not united: a self-intersecting offset stays as Clipper returned it.
    fn offset_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> Polygons {
        to_polygons(raw_offset_closed(self, delta, join_type, miter_limit))
    }

    fn offset_ex_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> ExPolygons {
        poly_tree_to_ex_polygons(offset_paths(self, delta, join_type, miter_limit))
    }
}

impl Offset for [Polygon] {
    fn offset_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> Polygons {
        to_polygons(offset_paths(self, delta, join_type, miter_limit))
    }

    fn offset_ex_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> ExPolygons {
        poly_tree_to_ex_polygons(offset_paths(self, delta, join_type, miter_limit))
    }
}

impl Offset for ExPolygon {
    fn offset_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> Polygons {
        to_polygons(expolygons_offset_raw([self], delta, join_type, miter_limit).0)
    }

    fn offset_ex_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> ExPolygons {
        let paths = expolygons_offset_raw([self], delta, join_type, miter_limit).0;
        clipper_paths_to_ex_polygons(&paths, false)
    }
}

macro_rules! offset_expolygon_lists {
    ($($t:ty),*) => {$(
        impl Offset for [$t] {
            fn offset_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> Polygons {
                #[allow(clippy::map_identity)]
                let expolygons = self.iter().map(|ex| -> &ExPolygon { ex });
                to_polygons(expolygons_offset(expolygons, delta, join_type, miter_limit))
            }

            fn offset_ex_with(
                &self,
                delta: f32,
                join_type: JoinType,
                miter_limit: f64,
            ) -> ExPolygons {
                #[allow(clippy::map_identity)]
                let expolygons = self.iter().map(|ex| -> &ExPolygon { ex });
                let paths = expolygons_offset_raw(expolygons, delta, join_type, miter_limit).0;
                poly_tree_to_ex_polygons(clipper_union(&paths, PolyFillType::NonZero))
            }
        }
    )*};
}
offset_expolygon_lists!(ExPolygon, &ExPolygon);

impl<T> Offset for Vec<T>
where
    [T]: Offset,
{
    fn offset_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> Polygons {
        self[..].offset_with(delta, join_type, miter_limit)
    }

    fn offset_ex_with(&self, delta: f32, join_type: JoinType, miter_limit: f64) -> ExPolygons {
        self[..].offset_ex_with(delta, join_type, miter_limit)
    }
}

pub fn offset(src: &(impl Offset + ?Sized), delta: f32) -> Polygons {
    src.offset_with(delta, DEFAULT_JOIN_TYPE, DEFAULT_MITER_LIMIT)
}

pub fn offset_with(
    src: &(impl Offset + ?Sized),
    delta: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Polygons {
    src.offset_with(delta, join_type, miter_limit)
}

pub fn offset_ex(src: &(impl Offset + ?Sized), delta: f32) -> ExPolygons {
    src.offset_ex_with(delta, DEFAULT_JOIN_TYPE, DEFAULT_MITER_LIMIT)
}

pub fn offset_ex_with(
    src: &(impl Offset + ?Sized),
    delta: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> ExPolygons {
    src.offset_ex_with(delta, join_type, miter_limit)
}

/// `offset(Polyline(s), delta)`: square joins and butt ends.
pub fn offset_polylines(polylines: &(impl PathsProvider + ?Sized), delta: f32) -> Polygons {
    let (join_type, miter_limit) = (DEFAULT_LINE_JOIN_TYPE, DEFAULT_LINE_MITER_LIMIT);
    offset_polylines_with(polylines, delta, join_type, miter_limit, DEFAULT_END_TYPE)
}

pub fn offset_polylines_with(
    polylines: &(impl PathsProvider + ?Sized),
    delta: f32,
    join_type: JoinType,
    miter_limit: f64,
    end_type: EndType,
) -> Polygons {
    let raw = raw_offset(polylines, delta, join_type, miter_limit, end_type);
    to_polygons(clipper_union(&raw, PolyFillType::NonZero))
}

/// The stroke of closed contours as polygons.
pub fn contour_to_polygons(
    polygons: &(impl PathsProvider + ?Sized),
    line_width: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Polygons {
    offset_polylines_with(
        polygons,
        line_width / 2.0,
        join_type,
        miter_limit,
        EndType::ClosedLine,
    )
}

pub fn union_safety_offset(src: &(impl Offset + ?Sized)) -> Polygons {
    offset(src, CLIPPER_SAFETY_OFFSET)
}

pub fn union_safety_offset_ex(src: &(impl Offset + ?Sized)) -> ExPolygons {
    offset_ex(src, CLIPPER_SAFETY_OFFSET)
}

pub fn expand(src: &(impl Offset + ?Sized), delta: f32) -> Polygons {
    offset(src, delta)
}

pub fn expand_ex(src: &(impl Offset + ?Sized), delta: f32) -> ExPolygons {
    offset_ex(src, delta)
}

pub fn shrink(src: &(impl Offset + ?Sized), delta: f32) -> Polygons {
    offset(src, -delta)
}

pub fn shrink_ex(src: &(impl Offset + ?Sized), delta: f32) -> ExPolygons {
    offset_ex(src, -delta)
}

fn offset2_paths<R: Solution>(
    expolygons: &[ExPolygon],
    delta1: f32,
    delta2: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> R {
    let paths = expolygons_offset(expolygons, delta1, join_type, miter_limit);
    offset_paths(&paths, delta2, join_type, miter_limit)
}

pub fn offset2(expolygons: &[ExPolygon], delta1: f32, delta2: f32) -> Polygons {
    offset2_with(
        expolygons,
        delta1,
        delta2,
        DEFAULT_JOIN_TYPE,
        DEFAULT_MITER_LIMIT,
    )
}

pub fn offset2_with(
    expolygons: &[ExPolygon],
    delta1: f32,
    delta2: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Polygons {
    to_polygons(offset2_paths(
        expolygons,
        delta1,
        delta2,
        join_type,
        miter_limit,
    ))
}

pub fn offset2_ex(expolygons: &[ExPolygon], delta1: f32, delta2: f32) -> ExPolygons {
    offset2_ex_with(
        expolygons,
        delta1,
        delta2,
        DEFAULT_JOIN_TYPE,
        DEFAULT_MITER_LIMIT,
    )
}

pub fn offset2_ex_with(
    expolygons: &[ExPolygon],
    delta1: f32,
    delta2: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> ExPolygons {
    poly_tree_to_ex_polygons(offset2_paths(
        expolygons,
        delta1,
        delta2,
        join_type,
        miter_limit,
    ))
}

/// Closing of polygons, or of surfaces taken as polygons, through `expand_paths` and
/// `shrink_paths`. Expolygons use `closing_ex_expolygons`.
pub fn closing(polygons: &(impl PathsProvider + ?Sized), delta1: f32, delta2: f32) -> Polygons {
    closing_with(
        polygons,
        delta1,
        delta2,
        DEFAULT_JOIN_TYPE,
        DEFAULT_MITER_LIMIT,
    )
}

pub fn closing_with(
    polygons: &(impl PathsProvider + ?Sized),
    delta1: f32,
    delta2: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Polygons {
    let expanded: Paths = expand_paths(polygons, delta1, join_type, miter_limit);
    to_polygons(shrink_paths(&expanded, delta2, join_type, miter_limit))
}

pub fn closing_ex(
    polygons: &(impl PathsProvider + ?Sized),
    delta1: f32,
    delta2: f32,
) -> ExPolygons {
    closing_ex_with(
        polygons,
        delta1,
        delta2,
        DEFAULT_JOIN_TYPE,
        DEFAULT_MITER_LIMIT,
    )
}

pub fn closing_ex_with(
    polygons: &(impl PathsProvider + ?Sized),
    delta1: f32,
    delta2: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> ExPolygons {
    let expanded: Paths = expand_paths(polygons, delta1, join_type, miter_limit);
    poly_tree_to_ex_polygons(shrink_paths(&expanded, delta2, join_type, miter_limit))
}

/// `closing_ex(ExPolygons or Surfaces, delta)`, which is `offset2_ex`.
pub fn closing_ex_expolygons(expolygons: &[ExPolygon], delta: f32) -> ExPolygons {
    offset2_ex(expolygons, delta, -delta)
}

/// Opening of polygons, expolygons or surfaces.
pub fn opening(polygons: &(impl PathsProvider + ?Sized), delta1: f32, delta2: f32) -> Polygons {
    opening_with(
        polygons,
        delta1,
        delta2,
        DEFAULT_JOIN_TYPE,
        DEFAULT_MITER_LIMIT,
    )
}

pub fn opening_with(
    polygons: &(impl PathsProvider + ?Sized),
    delta1: f32,
    delta2: f32,
    join_type: JoinType,
    miter_limit: f64,
) -> Polygons {
    let shrunk: Paths = shrink_paths(polygons, delta1, join_type, miter_limit);
    to_polygons(expand_paths(&shrunk, delta2, join_type, miter_limit))
}

/// `opening_ex(ExPolygons or Surfaces, delta)`, which is `offset2_ex`.
pub fn opening_ex(expolygons: &[ExPolygon], delta: f32) -> ExPolygons {
    offset2_ex(expolygons, -delta, delta)
}

/// The paths are computed first and united into a tree by a second pass, because Clipper is
/// slow to nest overlapping input.
fn clipper_do_polytree(
    clip_type: ClipType,
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    fill_type: PolyFillType,
) -> PolyTree {
    let output: Paths = clipper_do(clip_type, subject, clip, fill_type);
    if output.is_empty() {
        PolyTree::default()
    } else {
        clipper_union(&output, fill_type)
    }
}

/// `_clipper`.
pub fn clipper_polygons(
    clip_type: ClipType,
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    fill_type: PolyFillType,
    do_safety_offset: ApplySafetyOffset,
) -> Polygons {
    to_polygons(match do_safety_offset {
        ApplySafetyOffset::No => clipper_do(clip_type, subject, clip, fill_type),
        ApplySafetyOffset::Yes => clipper_do(clip_type, subject, &safety_offset(clip), fill_type),
    })
}

/// `_clipper_ex`.
pub fn clipper_ex(
    clip_type: ClipType,
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    fill_type: PolyFillType,
    do_safety_offset: ApplySafetyOffset,
) -> ExPolygons {
    poly_tree_to_ex_polygons(match do_safety_offset {
        ApplySafetyOffset::No => clipper_do_polytree(clip_type, subject, clip, fill_type),
        ApplySafetyOffset::Yes => {
            clipper_do_polytree(clip_type, subject, &safety_offset(clip), fill_type)
        }
    })
}

pub fn diff(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> Polygons {
    let fill_type = PolyFillType::NonZero;
    clipper_polygons(
        ClipType::Difference,
        subject,
        clip,
        fill_type,
        do_safety_offset,
    )
}

pub fn intersection(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> Polygons {
    let fill_type = PolyFillType::NonZero;
    clipper_polygons(
        ClipType::Intersection,
        subject,
        clip,
        fill_type,
        do_safety_offset,
    )
}

/// Studio ignores the safety offset for a single expolygon minus a single expolygon
/// (ClipperUtils.hpp:470-479); pass `No` there.
pub fn diff_ex(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> ExPolygons {
    clipper_ex(
        ClipType::Difference,
        subject,
        clip,
        PolyFillType::NonZero,
        do_safety_offset,
    )
}

pub fn intersection_ex(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> ExPolygons {
    clipper_ex(
        ClipType::Intersection,
        subject,
        clip,
        PolyFillType::NonZero,
        do_safety_offset,
    )
}

pub fn xor_ex(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> ExPolygons {
    clipper_ex(
        ClipType::Xor,
        subject,
        clip,
        PolyFillType::NonZero,
        do_safety_offset,
    )
}

fn clip_near_subject(subject: BoundingBox, clip: &(impl PathsProvider + ?Sized)) -> Polygons {
    clip_clipper_polygons_with_subject_bbox(clip, &subject.inflated(SCALED_EPSILON), false)
}

/// `diff`, first dropping the points of the clip polygons far from the subject.
pub fn diff_clipped(
    subject: &[Polygon],
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> Polygons {
    diff(
        subject,
        &clip_near_subject(polygon::get_extents(subject), clip),
        do_safety_offset,
    )
}

/// `diff_clipped(ExPolygons, ...)`.
pub fn diff_clipped_ex(
    subject: &[ExPolygon],
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> ExPolygons {
    let extents = crate::ex_polygon::get_extents(subject);
    diff_ex(subject, &clip_near_subject(extents, clip), do_safety_offset)
}

pub fn intersection_clipped(
    subject: &[Polygon],
    clip: &(impl PathsProvider + ?Sized),
    do_safety_offset: ApplySafetyOffset,
) -> Polygons {
    intersection(
        subject,
        &clip_near_subject(polygon::get_extents(subject), clip),
        do_safety_offset,
    )
}

pub fn union_(subject: &(impl PathsProvider + ?Sized)) -> Polygons {
    union_fill(subject, PolyFillType::NonZero)
}

/// `union_(Polygons, PolyFillType)`.
pub fn union_fill(subject: &(impl PathsProvider + ?Sized), fill_type: PolyFillType) -> Polygons {
    to_polygons(clipper_union(subject, fill_type))
}

/// `union_(Polygons, Polygons)`: both are subjects.
pub fn union_both(subject: &[Polygon], subject2: &[Polygon]) -> Polygons {
    union_(&[subject, subject2].concat())
}

/// `union_(Polygons, ExPolygon)`: the second one is a clip polygon.
pub fn union_with_clip(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
) -> Polygons {
    to_polygons(clipper_do(
        ClipType::Union,
        subject,
        clip,
        PolyFillType::NonZero,
    ))
}

pub fn union_ex(subject: &(impl PathsProvider + ?Sized)) -> ExPolygons {
    union_ex_fill(subject, PolyFillType::NonZero)
}

/// `union_ex(Polygons, PolyFillType)`.
pub fn union_ex_fill(
    subject: &(impl PathsProvider + ?Sized),
    fill_type: PolyFillType,
) -> ExPolygons {
    clipper_ex(
        ClipType::Union,
        subject,
        &EmptyPaths,
        fill_type,
        ApplySafetyOffset::No,
    )
}

/// `union_ex(ExPolygons, ExPolygons)`: both are subjects.
pub fn union_ex_both(poly1: &[ExPolygon], poly2: &[ExPolygon]) -> ExPolygons {
    union_ex(&poly1.iter().chain(poly2).collect::<Vec<_>>())
}

/// `union_ex(ExPolygons, Polygons)`: the second ones are clip polygons.
pub fn union_ex_with_clip(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
) -> ExPolygons {
    clipper_ex(
        ClipType::Union,
        subject,
        clip,
        PolyFillType::NonZero,
        ApplySafetyOffset::No,
    )
}

/// `_clipper_pl_open`.
fn clipper_pl_open(
    clip_type: ClipType,
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
) -> Polylines {
    let mut clipper = Clipper::new();
    clipper.add_paths(subject.paths(), PolyType::Subject, false);
    clipper.add_paths(clip.paths(), PolyType::Clip, true);
    poly_tree_to_polylines(PolyTree::execute(
        &mut clipper,
        clip_type,
        PolyFillType::NonZero,
    ))
}

/// `_clipper_pl_recombine`: joins pieces with a common end, since a contour may have been
/// opened inside of the clipping area.
fn clipper_pl_recombine(polylines: &mut Polylines) {
    let mut i = 0;
    while i < polylines.len() {
        let mut j = i + 1;
        while j < polylines.len() {
            let ends = |p: &Polyline| (p.points[0], p.points[p.points.len() - 1]);
            let (i_front, i_back) = ends(&polylines[i]);
            let (j_front, j_back) = ends(&polylines[j]);
            let append = i_back == j_front;
            let prepend = !append && i_front == j_back;
            let prepend_reversed = !append && !prepend && i_front == j_front;
            if !(append || prepend || prepend_reversed || i_back == j_back) {
                j += 1;
                continue;
            }
            // Clipper does not preserve the orientation of open paths.
            let mut other = polylines.remove(j).points;
            if !append && !prepend {
                other.reverse();
            }
            let points = &mut polylines[i].points;
            if prepend || prepend_reversed {
                other.pop();
                points.splice(0..0, other);
            } else {
                points.extend_from_slice(&other[1..]);
            }
        }
        i += 1;
    }
}

/// `_clipper_pl_closed`.
fn clipper_pl_closed(clip_type: ClipType, subject: &[Polygon], clip: &[Polygon]) -> Polylines {
    let mut out = clipper_pl_open(clip_type, &polygon::to_polylines(subject), clip);
    clipper_pl_recombine(&mut out);
    out
}

/// Polylines outside of the clip polygons.
pub fn diff_pl(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
) -> Polylines {
    clipper_pl_open(ClipType::Difference, subject, clip)
}

/// Polylines inside of the clip polygons.
pub fn intersection_pl(
    subject: &(impl PathsProvider + ?Sized),
    clip: &(impl PathsProvider + ?Sized),
) -> Polylines {
    clipper_pl_open(ClipType::Intersection, subject, clip)
}

/// `diff_pl(Polygons, Polygons)`: the outlines of the subject.
pub fn diff_pl_closed(subject: &[Polygon], clip: &[Polygon]) -> Polylines {
    clipper_pl_closed(ClipType::Difference, subject, clip)
}

/// `intersection_pl(Polygons, Polygons)`: the outlines of the subject.
pub fn intersection_pl_closed(subject: &[Polygon], clip: &[Polygon]) -> Polylines {
    clipper_pl_closed(ClipType::Intersection, subject, clip)
}

/// `_clipper_ln`: only the ends of a clipped piece are kept.
fn clipper_ln(clip_type: ClipType, subject: &[Line], clip: &[Polygon]) -> Lines {
    let polylines: Polylines = subject.iter().map(|l| vec![l.a, l.b].into()).collect();
    let mut out = Lines::new();
    for polyline in clipper_pl_open(clip_type, &polylines, clip) {
        if let [front, .., back] = polyline.points[..] {
            out.push(Line::new(front, back));
        }
    }
    out
}

pub fn diff_ln(subject: &[Line], clip: &[Polygon]) -> Lines {
    clipper_ln(ClipType::Difference, subject, clip)
}

pub fn intersection_ln(subject: &[Line], clip: &[Polygon]) -> Lines {
    clipper_ln(ClipType::Intersection, subject, clip)
}

/// Nests contours by the even-odd rule, thus without a union.
pub fn union_pt(subject: &(impl PathsProvider + ?Sized)) -> PolyTree {
    clipper_union(subject, PolyFillType::EvenOdd)
}

/// `order_nodes`: chains sibling nodes by their first points.
pub fn order_nodes(polytree: &PolyTree, nodes: &[usize]) -> Vec<usize> {
    let points: Vec<Point> = nodes.iter().map(|&n| polytree.node(n).contour[0]).collect();
    chain_points(&points, None)
        .into_iter()
        .map(|i| nodes[i])
        .collect()
}

/// Nested contours, each before the ones inside of it, all counter-clockwise.
pub fn union_pt_chained_outside_in(subject: &(impl PathsProvider + ?Sized)) -> Polygons {
    let polytree = union_pt(subject);
    let mut out = Polygons::new();
    let mut stack = order_nodes(&polytree, polytree.childs());
    stack.reverse();
    while let Some(n) = stack.pop() {
        let node = polytree.node(n);
        let mut contour = node.contour.clone();
        if polytree.is_hole(n) {
            contour.reverse();
        }
        out.push(contour.into());
        stack.extend(order_nodes(&polytree, &node.childs).into_iter().rev());
    }
    out
}

fn simplify<R: Solution>(subject: &(impl PathsProvider + ?Sized), preserve_collinear: bool) -> R {
    let mut c = Clipper::new();
    c.preserve_collinear(preserve_collinear);
    c.strictly_simple(true);
    c.add_paths(subject.paths(), PolyType::Subject, true);
    R::execute(&mut c, ClipType::Union, PolyFillType::NonZero)
}

pub fn simplify_polygons(
    subject: &(impl PathsProvider + ?Sized),
    preserve_collinear: bool,
) -> Polygons {
    to_polygons(simplify(subject, preserve_collinear))
}

pub fn simplify_polygons_ex(
    subject: &(impl PathsProvider + ?Sized),
    preserve_collinear: bool,
) -> ExPolygons {
    if preserve_collinear {
        poly_tree_to_ex_polygons(simplify(subject, true))
    } else {
        union_ex(&simplify_polygons(subject, false))
    }
}

/// Outer contours that are not inside of a hole.
pub fn top_level_islands(polygons: &(impl PathsProvider + ?Sized)) -> Polygons {
    let polytree = union_pt(polygons);
    polytree
        .childs()
        .iter()
        .map(|&n| polytree.node(n).contour.clone().into())
        .collect()
}

/// An outer offset shall not split the input contour.
fn fix_after_outer_offset(input: &Path, fill_type: PolyFillType, reverse_result: bool) -> Paths {
    if input.is_empty() {
        return Paths::new();
    }
    let mut clipper = Clipper::new();
    clipper.add_path(input, PolyType::Subject, true);
    clipper.reverse_solution(reverse_result);
    Paths::execute(&mut clipper, ClipType::Union, fill_type)
}

/// An inner offset may split the input contour, but no piece shall be inside another.
fn fix_after_inner_offset(input: &Path, fill_type: PolyFillType, reverse_result: bool) -> Paths {
    if input.is_empty() {
        return Paths::new();
    }
    let mut clipper = Clipper::new();
    clipper.add_path(input, PolyType::Subject, true);
    let [lb, rb, rt, lt] = outer_rectangle(clipper.get_bounds());
    let outer = if fill_type == PolyFillType::Positive {
        [lb, lt, rt, rb]
    } else {
        [lb, rb, rt, lt]
    };
    clipper.add_path(&outer, PolyType::Subject, true);
    clipper.reverse_solution(reverse_result);
    let mut solution = Paths::execute(&mut clipper, ClipType::Union, fill_type);
    solution.remove_outermost_polygon();
    solution
}

/// Offsets each vertex by its own delta. The deltas are all positive or all negative.
pub fn mittered_offset_path_scaled(contour: &[Point], deltas: &[f32], miter_limit: f64) -> Path {
    let mut out = Path::new();
    if deltas.len() <= 2 {
        return out;
    }
    let miter_limit = if miter_limit > 2.0 {
        2.0 / (miter_limit * miter_limit)
    } else {
        0.5
    };
    let perp = |v: Vec2d| Vec2d::new(v.y, -v.x);
    let mut add_offset_point = |pt: Vec2d| {
        let half = |v: f64| 0.5 - f64::from(u8::from(v < 0.0));
        out.push((pt + Vec2d::new(half(pt.x), half(pt.y))).trunc());
    };
    // Points closer than the shortest edge length are skipped.
    let max_delta = deltas
        .iter()
        .copied()
        .reduce(|a, b| if a < b { b } else { a });
    let lmin = f64::from(max_delta.unwrap_or_default()) * CLIPPER_OFFSET_SHORTEST_EDGE_FACTOR;
    let l2min = lmin * lmin;
    let far = |a: Vec2d, b: Vec2d| (a - b).squared_norm() > l2min;

    let first = contour[0].cast();
    let mut pt = first;
    let Some(ilast) = (1..contour.len())
        .rev()
        .find(|&i| far(contour[i].cast(), pt))
    else {
        return out;
    };
    let mut nprev = perp(pt - contour[ilast].cast()).normalized();
    let mut i = 0;
    loop {
        let next = (i + 1..=ilast).find(|&j| far(contour[j].cast(), pt));
        let ptnext = next.map_or(first, |j| contour[j].cast());
        if next.is_none() {
            // The last edge is too short, merge it with the previous one.
            i = ilast;
        }
        let nnext = perp(ptnext - pt).normalized();
        let delta = f64::from(deltas[i]);
        let sin_a = cross2(nprev, nnext).clamp(-1.0, 1.0);
        let convex = sin_a * delta;
        if convex <= -1.0 {
            // Concave corner.
            add_offset_point(pt + nprev * delta);
            add_offset_point(pt);
            add_offset_point(pt + nnext * delta);
        } else {
            let dot = nprev.dot(nnext);
            let r = 1.0 + dot;
            if convex < 1.0 && dot > 0.0 {
                // Nearly parallel.
                add_offset_point(pt + nprev * delta);
            } else if r >= miter_limit {
                add_offset_point(pt + (nprev + nnext) * (delta / r));
            } else {
                let dx = (sin_a.atan2(dot) / 4.0).tan();
                add_offset_point(pt + (nprev - perp(nprev) * dx) * delta);
                add_offset_point(pt + (nnext + perp(nnext) * dx) * delta);
            }
        }
        if i == ilast {
            return out;
        }
        nprev = nnext;
        pt = ptnext;
        i = next.unwrap_or(ilast);
    }
}

/// Contours and holes of `variable_offset_*`, all counter-clockwise. `deltas` holds one
/// list per contour of the expolygon, the outer one first.
fn variable_offset(
    expoly: &ExPolygon,
    deltas: &[Vec<f32>],
    miter_limit: f64,
    outer: bool,
) -> (Paths, Paths) {
    let offset = |contour: &Polygon, deltas: &[f32], grow: bool| {
        let path = mittered_offset_path_scaled(&contour.points, deltas, miter_limit);
        let fill_type = if outer {
            PolyFillType::Positive
        } else {
            PolyFillType::Negative
        };
        if grow {
            fix_after_outer_offset(&path, fill_type, false)
        } else {
            fix_after_inner_offset(&path, fill_type, true)
        }
    };
    let contours = offset(&expoly.contour, &deltas[0], outer);
    let holes = expoly.holes.iter().zip(&deltas[1..]);
    (
        contours,
        holes
            .flat_map(|(hole, deltas)| offset(hole, deltas, !outer))
            .collect(),
    )
}

fn subtract_variable_offset_holes((contours, holes): (Paths, Paths)) -> Polygons {
    to_polygons(if holes.is_empty() {
        contours
    } else {
        clipper_do(
            ClipType::Difference,
            &contours,
            &holes,
            PolyFillType::NonZero,
        )
    })
}

fn subtract_variable_offset_holes_ex((contours, holes): (Paths, Paths)) -> ExPolygons {
    if holes.is_empty() {
        return contours
            .into_iter()
            .map(|path| Polygon::from(path).into())
            .collect();
    }
    let fill_type = PolyFillType::NonZero;
    poly_tree_to_ex_polygons(clipper_do(
        ClipType::Difference,
        &contours,
        &holes,
        fill_type,
    ))
}

/// Deltas are zero or negative.
pub fn variable_offset_inner(
    expoly: &ExPolygon,
    deltas: &[Vec<f32>],
    miter_limit: f64,
) -> Polygons {
    subtract_variable_offset_holes(variable_offset(expoly, deltas, miter_limit, false))
}

/// Deltas are zero or positive.
pub fn variable_offset_outer(
    expoly: &ExPolygon,
    deltas: &[Vec<f32>],
    miter_limit: f64,
) -> Polygons {
    subtract_variable_offset_holes(variable_offset(expoly, deltas, miter_limit, true))
}

pub fn variable_offset_inner_ex(
    expoly: &ExPolygon,
    deltas: &[Vec<f32>],
    miter_limit: f64,
) -> ExPolygons {
    subtract_variable_offset_holes_ex(variable_offset(expoly, deltas, miter_limit, false))
}

pub fn variable_offset_outer_ex(
    expoly: &ExPolygon,
    deltas: &[Vec<f32>],
    miter_limit: f64,
) -> ExPolygons {
    subtract_variable_offset_holes_ex(variable_offset(expoly, deltas, miter_limit, true))
}
