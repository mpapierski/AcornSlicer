// SPDX-License-Identifier: AGPL-3.0-only
//! Clipper 6.2.9 polygon clipping as modified and compiled for libslic3r: Bambu Studio
//! v02.09.02.62, src/clipper/clipper.{hpp,cpp} (Angus Johnson, Boost Software License
//! 1.0; changes by Vojtech Bubnik, Prusa Research, and Bambu Lab).
//!
//! Functions keep the names and the order of the C++ file. Pointers became indices into
//! arenas that live as long as the `Clipper`. `mul_add` stands exactly where clang's
//! default `-ffp-contract=on` fuses a product into the enclosing sum on arm64; every
//! other product is rounded on its own.
use crate::point::{IntPoint, Point};
use crate::polytree::{PolyNode, PolyTree};
use crate::sort::std_sort;
use std::collections::BinaryHeap;
use std::ops::{Index, IndexMut};

pub type Path<P = Point> = Vec<P>;
pub type Paths<P = Point> = Vec<Path<P>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipType {
    Intersection,
    Union,
    Difference,
    Xor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PolyType {
    #[default]
    Subject,
    Clip,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PolyFillType {
    #[default]
    EvenOdd,
    NonZero,
    Positive,
    Negative,
}

/// `clipperException`. It only escapes for misuse of open paths; `Clipper::execute`
/// turns the others into an unsuccessful result, like `ExecuteInternal` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipperException;

type Attempt<T> = Result<T, ClipperException>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum EdgeSide {
    /// Zeroed memory: neither side.
    #[default]
    Unset,
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    RightToLeft,
    LeftToRight,
}

/// Edge not currently 'owning' a solution.
const UNASSIGNED: i32 = -1;
/// Edge that would otherwise close a path.
const SKIP: i32 = -2;
const HORIZONTAL: f64 = -1.0E+40;

type Ptr = u32;
const NULL: Ptr = Ptr::MAX;

#[derive(Clone, Copy, Default)]
struct TEdge<P> {
    /// Bottom point, with the largest Y of the edge.
    bot: P,
    curr: P,
    top: P,
    delta_x: i32,
    delta_y: i32,
    dx: f64,
    /// 1 or -1 by winding direction, 0 for open paths.
    wind_delta: i32,
    wind_cnt: i32,
    /// Winding count of the opposite polytype.
    wind_cnt2: i32,
    out_idx: i32,
    next: Ptr,
    prev: Ptr,
    next_in_lml: Ptr,
    next_in_ael: Ptr,
    prev_in_ael: Ptr,
    next_in_sel: Ptr,
    prev_in_sel: Ptr,
    poly_typ: PolyType,
    side: EdgeSide,
}

#[derive(Clone, Copy)]
struct IntersectNode<P> {
    edge1: Ptr,
    edge2: Ptr,
    pt: P,
}

#[derive(Clone, Copy)]
struct LocalMinimum {
    y: i32,
    left_bound: Ptr,
    right_bound: Ptr,
}

#[derive(Clone, Copy)]
struct OutPt<P> {
    idx: i32,
    pt: P,
    next: Ptr,
    prev: Ptr,
}

struct OutRec {
    idx: i32,
    is_hole: bool,
    is_open: bool,
    /// The ring that contains this one, see clipper.cpp.
    first_left: Ptr,
    poly_nd: Ptr,
    pts: Ptr,
    bottom_pt: Ptr,
}

#[derive(Clone, Copy)]
struct Join<P> {
    out_pt1: Ptr,
    out_pt2: Ptr,
    off_pt: P,
}

/// Arena addressed by the 32-bit indices that replace Clipper's pointers.
struct Arena<T>(Vec<T>);

impl<T> Index<Ptr> for Arena<T> {
    type Output = T;
    #[inline]
    fn index(&self, i: Ptr) -> &T {
        &self.0[i as usize]
    }
}

impl<T> IndexMut<Ptr> for Arena<T> {
    #[inline]
    fn index_mut(&mut self, i: Ptr) -> &mut T {
        &mut self.0[i as usize]
    }
}

/// Bounds of the added edges, Y growing downwards as in Clipper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// `(e1bot, e1top, e2bot, e2top, pt)`; the callback fills in the Z of `pt`.
pub type ZFillCallback<'a, P> = Box<dyn FnMut(&P, &P, &P, &P, &mut P) + 'a>;

#[inline]
pub(crate) fn round(val: f64) -> i32 {
    (if val < 0. { val - 0.5 } else { val + 0.5 }) as i32
}

//------------------------------------------------------------------------------
// Miscellaneous global functions
//------------------------------------------------------------------------------

/// Twice-halved shoelace sum, positive for counter-clockwise paths.
pub fn area<P: IntPoint>(poly: &[P]) -> f64 {
    if poly.len() < 3 {
        return 0.;
    }
    let mut a = 0.;
    let mut j = &poly[poly.len() - 1];
    for i in poly {
        a = (f64::from(j.x()) + f64::from(i.x())).mul_add(f64::from(j.y()) - f64::from(i.y()), a);
        j = i;
    }
    -a * 0.5
}

pub fn orientation<P: IntPoint>(poly: &[P]) -> bool {
    area(poly) >= 0.
}

/// The determinant of `PointInPolygon`, on differences taken in 32 bits.
#[inline]
fn side_of<P: IntPoint>(pt: &P, ip: &P, ip_next: &P) -> f64 {
    f64::from(ip.x().wrapping_sub(pt.x())).mul_add(
        f64::from(ip_next.y().wrapping_sub(pt.y())),
        -(f64::from(ip_next.x().wrapping_sub(pt.x())) * f64::from(ip.y().wrapping_sub(pt.y()))),
    )
}

/// One edge of `PointInPolygon`: `None` when `pt` lies on it, else whether it toggles.
#[inline]
fn crosses<P: IntPoint>(pt: &P, ip: &P, ip_next: &P) -> Option<bool> {
    if ip_next.y() == pt.y()
        && (ip_next.x() == pt.x()
            || (ip.y() == pt.y() && ((ip_next.x() > pt.x()) == (ip.x() < pt.x()))))
    {
        return None;
    }
    if (ip.y() < pt.y()) == (ip_next.y() < pt.y()) {
        return Some(false);
    }
    if ip.x() >= pt.x() {
        if ip_next.x() > pt.x() {
            return Some(true);
        }
    } else if ip_next.x() <= pt.x() {
        return Some(false);
    }
    let d = side_of(pt, ip, ip_next);
    if d == 0. {
        return None;
    }
    Some((d > 0.) == (ip_next.y() > ip.y()))
}

/// Returns 0 if false, +1 if true, -1 if `pt` is on the polygon boundary.
pub fn point_in_polygon<P: IntPoint>(pt: &P, path: &[P]) -> i32 {
    if path.len() < 3 {
        return 0;
    }
    let mut result = 0;
    for i in 1..=path.len() {
        let next = if i == path.len() { 0 } else { i };
        match crosses(pt, &path[i - 1], &path[next]) {
            None => return -1,
            Some(true) => result = 1 - result,
            Some(false) => {}
        }
    }
    result
}

#[inline]
fn slopes_equal(dx1: i32, dy1: i32, dx2: i32, dy2: i32) -> bool {
    i64::from(dy1) * i64::from(dx2) == i64::from(dx1) * i64::from(dy2)
}

#[inline]
fn slopes_equal_edges<P: IntPoint>(e1: &TEdge<P>, e2: &TEdge<P>) -> bool {
    slopes_equal(e1.delta_x, e1.delta_y, e2.delta_x, e2.delta_y)
}

#[inline]
fn slopes_equal_points<P: IntPoint>(pt1: &P, pt2: &P, pt3: &P) -> bool {
    slopes_equal(
        pt1.x().wrapping_sub(pt2.x()),
        pt1.y().wrapping_sub(pt2.y()),
        pt2.x().wrapping_sub(pt3.x()),
        pt2.y().wrapping_sub(pt3.y()),
    )
}

#[inline]
fn is_horizontal<P: IntPoint>(e: &TEdge<P>) -> bool {
    e.delta_y == 0
}

#[inline]
fn get_dx<P: IntPoint>(pt1: &P, pt2: &P) -> f64 {
    if pt1.y() == pt2.y() {
        HORIZONTAL
    } else {
        f64::from(pt2.x().wrapping_sub(pt1.x())) / f64::from(pt2.y().wrapping_sub(pt1.y()))
    }
}

#[inline]
fn top_x<P: IntPoint>(edge: &TEdge<P>, current_y: i32) -> i32 {
    if current_y == edge.top.y() {
        edge.top.x()
    } else {
        edge.bot.x().wrapping_add(round(
            edge.dx * f64::from(current_y.wrapping_sub(edge.bot.y())),
        ))
    }
}

fn intersect_point<P: IntPoint>(edge1: &TEdge<P>, edge2: &TEdge<P>) -> P {
    let mut ip = P::new(0, 0);
    if edge1.dx == edge2.dx {
        ip.set_y(edge1.curr.y());
        ip.set_x(top_x(edge1, ip.y()));
        return ip;
    } else if edge1.delta_x == 0 {
        ip.set_x(edge1.bot.x());
        ip.set_y(vertical_crossing(edge2, ip.x()));
    } else if edge2.delta_x == 0 {
        ip.set_x(edge2.bot.x());
        ip.set_y(vertical_crossing(edge1, ip.x()));
    } else {
        let b1 = (-f64::from(edge1.bot.y())).mul_add(edge1.dx, f64::from(edge1.bot.x()));
        let b2 = (-f64::from(edge2.bot.y())).mul_add(edge2.dx, f64::from(edge2.bot.x()));
        let q = (b2 - b1) / (edge1.dx - edge2.dx);
        ip.set_y(round(q));
        ip.set_x(if edge1.dx.abs() < edge2.dx.abs() {
            round(edge1.dx.mul_add(q, b1))
        } else {
            round(edge2.dx.mul_add(q, b2))
        });
    }

    if ip.y() < edge1.top.y() || ip.y() < edge2.top.y() {
        ip.set_y(edge1.top.y().max(edge2.top.y()));
        ip.set_x(if edge1.dx.abs() < edge2.dx.abs() {
            top_x(edge1, ip.y())
        } else {
            top_x(edge2, ip.y())
        });
    }
    // Finally, don't allow 'ip' to be BELOW curr.y (ie bottom of scanbeam).
    if ip.y() > edge1.curr.y() {
        ip.set_y(edge1.curr.y());
        // Use the more vertical edge to derive X.
        ip.set_x(if edge1.dx.abs() > edge2.dx.abs() {
            top_x(edge2, ip.y())
        } else {
            top_x(edge1, ip.y())
        });
    }
    ip
}

/// Y at which `edge` meets the vertical line at `x`.
#[inline]
fn vertical_crossing<P: IntPoint>(edge: &TEdge<P>, x: i32) -> i32 {
    if is_horizontal(edge) {
        edge.bot.y()
    } else {
        let b = f64::from(edge.bot.y()) - f64::from(edge.bot.x()) / edge.dx;
        round(f64::from(x) / edge.dx + b)
    }
}

/// Swaps the Xs (and Zs) of a horizontal so that its bottom meets the adjoining lower edge.
#[inline]
fn reverse_horizontal<P: IntPoint>(e: &mut TEdge<P>) {
    let (tx, bx) = (e.top.x(), e.bot.x());
    e.top.set_x(bx);
    e.bot.set_x(tx);
    let (tz, bz) = (e.top.z(), e.bot.z());
    e.top.set_z(bz);
    e.bot.set_z(tz);
}

fn pt2_is_between_pt1_and_pt3<P: IntPoint>(pt1: &P, pt2: &P, pt3: &P) -> bool {
    if pt1 == pt3 || pt1 == pt2 || pt3 == pt2 {
        false
    } else if pt1.x() != pt3.x() {
        (pt2.x() > pt1.x()) == (pt2.x() < pt3.x())
    } else {
        (pt2.y() > pt1.y()) == (pt2.y() < pt3.y())
    }
}

fn horz_segments_overlap(seg1a: i32, seg1b: i32, seg2a: i32, seg2b: i32) -> bool {
    seg1a.min(seg1b) < seg2a.max(seg2b) && seg2a.min(seg2b) < seg1a.max(seg1b)
}

#[inline]
fn e2_inserts_before_e1<P: IntPoint>(e1: &TEdge<P>, e2: &TEdge<P>) -> bool {
    if e2.curr.x() == e1.curr.x() {
        if e2.top.y() > e1.top.y() {
            e2.top.x() < top_x(e1, e2.top.y())
        } else {
            e1.top.x() > top_x(e2, e1.top.y())
        }
    } else {
        e2.curr.x() < e1.curr.x()
    }
}

fn get_overlap(a1: i32, a2: i32, b1: i32, b2: i32) -> Option<(i32, i32)> {
    let left = a1.min(a2).max(b1.min(b2));
    let right = a1.max(a2).min(b1.max(b2));
    (left < right).then_some((left, right))
}

/// The value of `WindCnt` against which a fill type compares: its winding distance.
#[inline]
fn filled(wind_cnt: i32, fill: PolyFillType) -> i32 {
    match fill {
        PolyFillType::Positive => wind_cnt,
        PolyFillType::Negative => -wind_cnt,
        _ => wind_cnt.abs(),
    }
}

//------------------------------------------------------------------------------
// OutPt list helpers
//------------------------------------------------------------------------------

type OutPts<P> = Arena<OutPt<P>>;

/// Twice the signed area is accumulated on 32-bit sums and differences.
fn area_out_rec<P: IntPoint>(pts: &OutPts<P>, start: Ptr) -> f64 {
    if start == NULL {
        return 0.;
    }
    let mut a = 0.;
    let mut op = start;
    loop {
        let (cur, prev) = (&pts[op], &pts[pts[op].prev]);
        a = f64::from(prev.pt.x().wrapping_add(cur.pt.x()))
            .mul_add(f64::from(prev.pt.y().wrapping_sub(cur.pt.y())), a);
        op = cur.next;
        if op == start {
            break;
        }
    }
    a * 0.5
}

fn point_in_out_pts<P: IntPoint>(pts: &OutPts<P>, pt: &P, start: Ptr) -> i32 {
    let mut result = 0;
    let mut op = start;
    loop {
        let next = pts[op].next;
        match crosses(pt, &pts[op].pt, &pts[next].pt) {
            None => return -1,
            Some(true) => result = 1 - result,
            Some(false) => {}
        }
        op = next;
        if op == start {
            return result;
        }
    }
}

fn poly2_contains_poly1<P: IntPoint>(pts: &OutPts<P>, out_pt1: Ptr, out_pt2: Ptr) -> bool {
    let mut op = out_pt1;
    loop {
        let res = point_in_out_pts(pts, &pts[op].pt, out_pt2);
        if res >= 0 {
            return res > 0;
        }
        op = pts[op].next;
        if op == out_pt1 {
            return true;
        }
    }
}

fn reverse_poly_pt_links<P: IntPoint>(pts: &mut OutPts<P>, pp: Ptr) {
    if pp == NULL {
        return;
    }
    let mut pp1 = pp;
    loop {
        let op = &mut pts[pp1];
        std::mem::swap(&mut op.next, &mut op.prev);
        pp1 = op.prev;
        if pp1 == pp {
            break;
        }
    }
}

fn first_is_bottom_pt<P: IntPoint>(pts: &OutPts<P>, btm_pt1: Ptr, btm_pt2: Ptr) -> bool {
    let slopes = |btm: Ptr| {
        let at = pts[btm].pt;
        let mut p = pts[btm].prev;
        while pts[p].pt == at && p != btm {
            p = pts[p].prev;
        }
        let before = get_dx(&at, &pts[p].pt).abs();
        p = pts[btm].next;
        while pts[p].pt == at && p != btm {
            p = pts[p].next;
        }
        (before, get_dx(&at, &pts[p].pt).abs())
    };
    let (dx1p, dx1n) = slopes(btm_pt1);
    let (dx2p, dx2n) = slopes(btm_pt2);
    (dx1p >= dx2p && dx1p >= dx2n) || (dx1n >= dx2p && dx1n >= dx2n)
}

fn get_bottom_pt<P: IntPoint>(pts: &OutPts<P>, mut pp: Ptr) -> Ptr {
    let mut dups = NULL;
    let mut p = pts[pp].next;
    while p != pp {
        let (a, b) = (pts[p].pt, pts[pp].pt);
        if a.y() > b.y() {
            pp = p;
            dups = NULL;
        } else if a.y() == b.y() && a.x() <= b.x() {
            if a.x() < b.x() {
                dups = NULL;
                pp = p;
            } else if pts[p].next != pp && pts[p].prev != pp {
                dups = p;
            }
        }
        p = pts[p].next;
    }
    if dups != NULL {
        // There appear to be at least 2 vertices at the bottom point.
        while dups != p {
            if !first_is_bottom_pt(pts, p, dups) {
                pp = dups;
            }
            dups = pts[dups].next;
            while pts[dups].pt != pts[pp].pt {
                dups = pts[dups].next;
            }
        }
    }
    pp
}

fn point_count<P: IntPoint>(pts: &OutPts<P>, start: Ptr) -> usize {
    if start == NULL {
        return 0;
    }
    let mut result = 0;
    let mut p = start;
    loop {
        result += 1;
        p = pts[p].next;
        if p == start {
            return result;
        }
    }
}

//------------------------------------------------------------------------------
// ClipperBase and Clipper
//------------------------------------------------------------------------------

/// `Clipper`, generic over the plain and the Z point (`ClipperLib` and `ClipperLib_Z`).
/// Like in Studio, `execute` consumes the local minima: add the paths again to reuse it.
pub struct Clipper<'a, P: IntPoint = Point> {
    /// Sorted by ascending Y, consumed from the back.
    minima_list: Vec<LocalMinimum>,
    edges: Arena<TEdge<P>>,
    preserve_collinear: bool,
    has_open_paths: bool,

    poly_outs: Arena<OutRec>,
    out_pts: OutPts<P>,
    out_pts_free: Ptr,
    joins: Vec<Join<P>>,
    ghost_joins: Vec<Join<P>>,
    intersect_list: Vec<IntersectNode<P>>,
    clip_type: ClipType,
    scanbeam: BinaryHeap<i32>,
    maxima: Vec<i32>,
    active_edges: Ptr,
    sorted_edges: Ptr,
    clip_fill_type: PolyFillType,
    subj_fill_type: PolyFillType,
    reverse_output: bool,
    using_poly_tree: bool,
    strict_simple: bool,
    z_fill: Option<ZFillCallback<'a, P>>,
}

impl<P: IntPoint> Default for Clipper<'_, P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, P: IntPoint> Clipper<'a, P> {
    pub fn new() -> Self {
        Self {
            minima_list: Vec::new(),
            edges: Arena(Vec::new()),
            preserve_collinear: false,
            has_open_paths: false,
            poly_outs: Arena(Vec::new()),
            out_pts: Arena(Vec::new()),
            out_pts_free: NULL,
            joins: Vec::new(),
            ghost_joins: Vec::new(),
            intersect_list: Vec::new(),
            clip_type: ClipType::Intersection,
            scanbeam: BinaryHeap::new(),
            maxima: Vec::new(),
            active_edges: NULL,
            sorted_edges: NULL,
            clip_fill_type: PolyFillType::EvenOdd,
            subj_fill_type: PolyFillType::EvenOdd,
            reverse_output: false,
            using_poly_tree: false,
            strict_simple: false,
            z_fill: None,
        }
    }

    /// Keep the inner vertices of collinear input runs.
    pub fn preserve_collinear(&mut self, value: bool) {
        self.preserve_collinear = value;
    }

    pub fn reverse_solution(&mut self, value: bool) {
        self.reverse_output = value;
    }

    pub fn strictly_simple(&mut self, value: bool) {
        self.strict_simple = value;
    }

    /// Ignored for points without Z.
    pub fn z_fill_function(&mut self, z_fill: impl FnMut(&P, &P, &P, &P, &mut P) + 'a) {
        self.z_fill = Some(Box::new(z_fill));
    }

    pub fn clear(&mut self) {
        self.minima_list.clear();
        self.edges.0.clear();
        self.has_open_paths = false;
        self.dispose_all_out_recs();
    }

    fn find_next_loc_min(&self, mut e: Ptr) -> Ptr {
        let edges = &self.edges;
        loop {
            while edges[e].bot != edges[edges[e].prev].bot || edges[e].curr == edges[e].top {
                e = edges[e].next;
            }
            if !is_horizontal(&edges[e]) && !is_horizontal(&edges[edges[e].prev]) {
                break;
            }
            while is_horizontal(&edges[edges[e].prev]) {
                e = edges[e].prev;
            }
            let e2 = e;
            while is_horizontal(&edges[e]) {
                e = edges[e].next;
            }
            if edges[e].top.y() == edges[edges[e].prev].bot.y() {
                continue; // ie just an intermediate horz.
            }
            if edges[edges[e2].prev].bot.x() < edges[e].bot.x() {
                e = e2;
            }
            break;
        }
        e
    }

    /// Neighbour in the direction of the bound, and against it.
    #[inline]
    fn along(&self, e: Ptr, forward: bool) -> Ptr {
        if forward {
            self.edges[e].next
        } else {
            self.edges[e].prev
        }
    }

    fn process_bound(&mut self, mut e: Ptr, next_is_forward: bool) -> Ptr {
        let fwd = next_is_forward;
        let mut result = e;

        if self.edges[e].out_idx == SKIP {
            // If edges still remain in the current bound beyond the skip edge then
            // create another LocMin and call process_bound once more.
            while self.edges[e].top.y() == self.edges[self.along(e, fwd)].bot.y() {
                e = self.along(e, fwd);
            }
            // Don't include top horizontals when parsing a bound a second time,
            // they will be contained in the opposite bound.
            while e != result && is_horizontal(&self.edges[e]) {
                e = self.along(e, !fwd);
            }
            if e == result {
                result = self.along(e, fwd);
            } else {
                // There are more edges in the bound beyond result starting with e.
                e = self.along(result, fwd);
                let loc_min = LocalMinimum {
                    y: self.edges[e].bot.y(),
                    left_bound: NULL,
                    right_bound: e,
                };
                self.edges[e].wind_delta = 0;
                result = self.process_bound(e, fwd);
                self.minima_list.push(loc_min);
            }
            return result;
        }

        if is_horizontal(&self.edges[e]) {
            // Open paths may not be a true local minima (ie e may be following a skip edge).
            // Also, consecutive horz. edges may start heading left before going right.
            let start = &self.edges[self.along(e, !fwd)];
            let x = self.edges[e].bot.x();
            let reverse = if is_horizontal(start) {
                // ie an adjoining horizontal skip edge
                start.bot.x() != x && start.top.x() != x
            } else {
                start.bot.x() != x
            };
            if reverse {
                reverse_horizontal(&mut self.edges[e]);
            }
        }

        let e_start = e;
        loop {
            let next = self.along(result, fwd);
            if self.edges[result].top.y() != self.edges[next].bot.y()
                || self.edges[next].out_idx == SKIP
            {
                break;
            }
            result = next;
        }
        let beyond = self.along(result, fwd);
        if is_horizontal(&self.edges[result]) && self.edges[beyond].out_idx != SKIP {
            // At the top of a bound, horizontals are added to the bound only when the
            // preceding edge attaches to the horizontal's left vertex, unless a Skip edge
            // is encountered when that becomes the top divide.
            let mut before = self.along(result, !fwd);
            while is_horizontal(&self.edges[before]) {
                before = self.along(before, !fwd);
            }
            let (x, limit) = (self.edges[before].top.x(), self.edges[beyond].top.x());
            if x > limit || (!fwd && x == limit) {
                result = before;
            }
        }
        loop {
            let before = self.along(e, !fwd);
            let before_top_x = self.edges[before].top.x();
            let next = self.along(e, fwd);
            let edge = &mut self.edges[e];
            if e != result {
                edge.next_in_lml = next;
            }
            if is_horizontal(edge) && e != e_start && edge.bot.x() != before_top_x {
                reverse_horizontal(edge);
            }
            if e == result {
                break;
            }
            e = next;
        }
        self.along(result, fwd) // the edge just beyond the current bound
    }

    /// Panics like Clipper throws when an open path is added as a clip.
    pub fn add_path(&mut self, pg: &[P], poly_typ: PolyType, closed: bool) -> bool {
        // Remove a duplicate end point from a closed input path and duplicate points
        // from the end of the input path.
        let mut cnt = pg.len();
        if closed {
            while cnt > 1 && pg[cnt - 1] == pg[0] {
                cnt -= 1;
            }
        }
        while cnt > 1 && pg[cnt - 1] == pg[cnt - 2] {
            cnt -= 1;
        }
        if cnt < if closed { 3 } else { 2 } {
            return false;
        }
        let base = self.edges.0.len();
        let result = self.add_path_internal(&pg[..cnt], poly_typ, closed);
        if !result {
            self.edges.0.truncate(base);
        }
        result
    }

    /// Adds every path and tells whether any of them produced an edge.
    pub fn add_paths<'p, I>(&mut self, paths: I, poly_typ: PolyType, closed: bool) -> bool
    where
        I: IntoIterator<Item = &'p [P]>,
        P: 'p,
    {
        let mut result = false;
        for pg in paths {
            result |= self.add_path(pg, poly_typ, closed);
        }
        result
    }

    fn remove_edge(&mut self, e: Ptr) -> Ptr {
        let (next, prev) = (self.edges[e].next, self.edges[e].prev);
        self.edges[prev].next = next;
        self.edges[next].prev = prev;
        next
    }

    fn add_path_internal(&mut self, pg: &[P], poly_typ: PolyType, closed: bool) -> bool {
        assert!(
            closed || poly_typ != PolyType::Clip,
            "AddPath: Open paths must be subject."
        );

        // 1. Basic (first) edge initialization.
        let base = self.edges.0.len();
        assert!(
            base + pg.len() < NULL as usize,
            "too many edges for one clipper"
        );
        let base = base as Ptr;
        let last = pg.len() as Ptr - 1;
        self.edges.0.extend(pg.iter().zip(0..).map(|(pt, i)| TEdge {
            curr: *pt,
            out_idx: UNASSIGNED,
            next: base + if i == last { 0 } else { i + 1 },
            prev: base + if i == 0 { last } else { i - 1 },
            next_in_lml: NULL,
            next_in_ael: NULL,
            prev_in_ael: NULL,
            next_in_sel: NULL,
            prev_in_sel: NULL,
            ..TEdge::default()
        }));
        let mut e_start = base;

        // 2. Remove duplicate vertices, and (when closed) collinear edges.
        let mut e = e_start;
        let mut loop_stop = e_start;
        loop {
            let (next, prev) = (self.edges[e].next, self.edges[e].prev);
            // nb: allows matching start and end points when not closed.
            if self.edges[e].curr == self.edges[next].curr && (closed || next != e_start) {
                if e == next {
                    break;
                }
                if e == e_start {
                    e_start = next;
                }
                e = self.remove_edge(e);
                loop_stop = e;
                continue;
            }
            if prev == next {
                break; // only two vertices
            } else if closed {
                let (a, b, c) = (
                    &self.edges[prev].curr,
                    &self.edges[e].curr,
                    &self.edges[next].curr,
                );
                if slopes_equal_points(a, b, c)
                    && (!self.preserve_collinear || !pt2_is_between_pt1_and_pt3(a, b, c))
                {
                    if e == e_start {
                        e_start = next;
                    }
                    self.remove_edge(e);
                    e = prev;
                    loop_stop = e;
                    continue;
                }
            }
            e = next;
            if e == loop_stop || (!closed && self.edges[e].next == e_start) {
                break;
            }
        }

        if (!closed && e == self.edges[e].next)
            || (closed && self.edges[e].prev == self.edges[e].next)
        {
            return false;
        }

        if !closed {
            self.has_open_paths = true;
            let prev = self.edges[e_start].prev;
            self.edges[prev].out_idx = SKIP;
        }

        // 3. Do second stage of edge initialization.
        let mut is_flat = true;
        let start_y = self.edges[e_start].curr.y();
        e = e_start;
        loop {
            let next = self.edges[e].next;
            let next_curr = self.edges[next].curr;
            let edge = &mut self.edges[e];
            if edge.curr.y() >= next_curr.y() {
                edge.bot = edge.curr;
                edge.top = next_curr;
            } else {
                edge.top = edge.curr;
                edge.bot = next_curr;
            }
            edge.delta_x = edge.top.x().wrapping_sub(edge.bot.x());
            edge.delta_y = edge.top.y().wrapping_sub(edge.bot.y());
            edge.dx = if edge.delta_y == 0 {
                HORIZONTAL
            } else {
                f64::from(edge.delta_x) / f64::from(edge.delta_y)
            };
            edge.poly_typ = poly_typ;
            e = next;
            if next_curr.y() != start_y {
                is_flat = false;
            }
            if e == e_start {
                break;
            }
        }

        // 4. Finally, add edge bounds to the local minima list.
        // Totally flat paths must be handled differently to avoid endless loops.
        if is_flat {
            if closed {
                return false;
            }
            let prev = self.edges[e].prev;
            self.edges[prev].out_idx = SKIP;
            let loc_min = LocalMinimum {
                y: self.edges[e].bot.y(),
                left_bound: NULL,
                right_bound: e,
            };
            self.edges[e].side = EdgeSide::Right;
            self.edges[e].wind_delta = 0;
            loop {
                if self.edges[e].bot.x() != self.edges[self.edges[e].prev].top.x() {
                    reverse_horizontal(&mut self.edges[e]);
                }
                let next = self.edges[e].next;
                if self.edges[next].out_idx == SKIP {
                    break;
                }
                self.edges[e].next_in_lml = next;
                e = next;
            }
            self.minima_list.push(loc_min);
            return true;
        }

        // Workaround to avoid an endless loop in the while loop below when
        // open paths have matching start and end points.
        let prev = self.edges[e].prev;
        if self.edges[prev].bot == self.edges[prev].top {
            e = self.edges[e].next;
        }

        let mut e_min = NULL;
        loop {
            e = self.find_next_loc_min(e);
            if e == e_min {
                break;
            } else if e_min == NULL {
                e_min = e;
            }

            // E and E.Prev now share a local minima (left aligned if horizontal).
            // Compare their slopes to find which starts which bound.
            let prev = self.edges[e].prev;
            let left_bound_is_forward = self.edges[e].dx >= self.edges[prev].dx;
            let (lb, rb) = if left_bound_is_forward {
                (e, prev)
            } else {
                (prev, e)
            };
            let mut loc_min = LocalMinimum {
                y: self.edges[e].bot.y(),
                left_bound: lb,
                right_bound: rb,
            };
            self.edges[lb].side = EdgeSide::Left;
            self.edges[rb].side = EdgeSide::Right;

            let wind_delta = if !closed {
                0
            } else if self.edges[lb].next == rb {
                -1
            } else {
                1
            };
            self.edges[lb].wind_delta = wind_delta;
            self.edges[rb].wind_delta = -wind_delta;

            e = self.process_bound(lb, left_bound_is_forward);
            if self.edges[e].out_idx == SKIP {
                e = self.process_bound(e, left_bound_is_forward);
            }
            let mut e2 = self.process_bound(rb, !left_bound_is_forward);
            if self.edges[e2].out_idx == SKIP {
                e2 = self.process_bound(e2, !left_bound_is_forward);
            }

            if self.edges[lb].out_idx == SKIP {
                loc_min.left_bound = NULL;
            } else if self.edges[rb].out_idx == SKIP {
                loc_min.right_bound = NULL;
            }
            self.minima_list.push(loc_min);
            if !left_bound_is_forward {
                e = e2;
            }
        }
        true
    }

    /// Bounds of the edges referenced by the local minima, which must be of closed paths.
    pub fn get_bounds(&self) -> IntRect {
        let Some(first) = self.minima_list.first() else {
            return IntRect::default();
        };
        let bot = &self.edges[first.left_bound].bot;
        let mut result = IntRect {
            left: bot.x(),
            top: bot.y(),
            right: bot.x(),
            bottom: bot.y(),
        };
        for lm in &self.minima_list {
            result.bottom = result.bottom.max(self.edges[lm.left_bound].bot.y());
            for bound in [lm.left_bound, lm.right_bound] {
                let mut e = &self.edges[bound];
                loop {
                    result.left = result.left.min(e.bot.x());
                    result.right = result.right.max(e.bot.x());
                    if e.next_in_lml == NULL {
                        break;
                    }
                    e = &self.edges[e.next_in_lml];
                }
                result.left = result.left.min(e.top.x());
                result.right = result.right.max(e.top.x());
                result.top = result.top.min(e.top.y());
            }
        }
        result
    }

    fn reset(&mut self) {
        std_sort(&mut self.minima_list, |lm1, lm2| lm1.y < lm2.y);
        for lm in &self.minima_list {
            for (bound, side) in [
                (lm.left_bound, EdgeSide::Left),
                (lm.right_bound, EdgeSide::Right),
            ] {
                if bound != NULL {
                    let e = &mut self.edges[bound];
                    e.curr = e.bot;
                    e.side = side;
                    e.out_idx = UNASSIGNED;
                }
            }
        }
        self.scanbeam.clear();
        self.maxima.clear();
        self.active_edges = NULL;
        self.sorted_edges = NULL;
        // An aborted run leaves its intersections behind, with dangling edges in C++.
        self.intersect_list.clear();
        self.scanbeam.extend(self.minima_list.iter().map(|lm| lm.y));
    }

    /// Clips into plain paths. Panics like Clipper throws when open paths were added.
    /// An unsuccessful run returns false and an empty solution.
    pub fn execute(
        &mut self,
        clip_type: ClipType,
        solution: &mut Paths<P>,
        subj_fill_type: PolyFillType,
        clip_fill_type: PolyFillType,
    ) -> bool {
        assert!(
            !self.has_open_paths,
            "Error: PolyTree struct is needed for open path clipping."
        );
        solution.clear();
        self.subj_fill_type = subj_fill_type;
        self.clip_fill_type = clip_fill_type;
        self.clip_type = clip_type;
        self.using_poly_tree = false;
        let succeeded = self.execute_internal();
        if succeeded {
            self.build_result(solution);
        }
        self.dispose_all_out_recs();
        succeeded
    }

    /// Clips into a tree. Like in Clipper, an unsuccessful run leaves `polytree` as it was.
    pub fn execute_tree(
        &mut self,
        clip_type: ClipType,
        polytree: &mut PolyTree<P>,
        subj_fill_type: PolyFillType,
        clip_fill_type: PolyFillType,
    ) -> bool {
        self.subj_fill_type = subj_fill_type;
        self.clip_fill_type = clip_fill_type;
        self.clip_type = clip_type;
        self.using_poly_tree = true;
        let succeeded = self.execute_internal();
        if succeeded {
            self.build_result2(polytree);
        }
        self.dispose_all_out_recs();
        succeeded
    }

    fn pop_scanbeam(&mut self) -> Option<i32> {
        let y = self.scanbeam.pop()?;
        while self.scanbeam.peek() == Some(&y) {
            self.scanbeam.pop();
        }
        Some(y)
    }

    fn sweep(&mut self) -> Attempt<bool> {
        let Some(mut bot_y) = self.pop_scanbeam() else {
            return Ok(true);
        };
        loop {
            self.insert_local_minima_into_ael(bot_y);
            self.process_horizontals()?;
            self.ghost_joins.clear();
            let Some(top_y) = self.pop_scanbeam() else {
                break;
            };
            if !self.process_intersections(top_y)? {
                return Ok(false);
            }
            self.process_edges_at_top_of_scanbeam(top_y)?;
            bot_y = top_y;
            if self.scanbeam.is_empty() && self.minima_list.is_empty() {
                break;
            }
        }
        Ok(true)
    }

    fn execute_internal(&mut self) -> bool {
        self.reset();
        if self.minima_list.is_empty() {
            return true;
        }
        let succeeded = self.sweep().unwrap_or(false);
        if succeeded {
            // Fix orientations.
            for i in 0..self.poly_outs.0.len() as Ptr {
                let out_rec = &self.poly_outs[i];
                if out_rec.pts != NULL && !out_rec.is_open {
                    self.fix_orientation(i);
                }
            }
            self.join_common_edges();
            // Unfortunately fixup_out_polygon() must be done after join_common_edges().
            for i in 0..self.poly_outs.0.len() as Ptr {
                if self.poly_outs[i].pts != NULL {
                    if self.poly_outs[i].is_open {
                        self.fixup_out_polyline(i);
                    } else {
                        self.fixup_out_polygon(i);
                    }
                }
            }
            if self.strict_simple {
                self.do_simple_polygons();
            }
        }
        self.joins.clear();
        self.ghost_joins.clear();
        succeeded
    }

    fn fix_orientation(&mut self, i: Ptr) {
        let out_rec = &self.poly_outs[i];
        if (out_rec.is_hole ^ self.reverse_output)
            == (area_out_rec(&self.out_pts, out_rec.pts) > 0.)
        {
            reverse_poly_pt_links(&mut self.out_pts, out_rec.pts);
        }
    }

    fn allocate_out_pt(&mut self, out_pt: OutPt<P>) -> Ptr {
        if self.out_pts_free != NULL {
            let pt = self.out_pts_free;
            self.out_pts_free = self.out_pts[pt].next;
            self.out_pts[pt] = out_pt;
            pt
        } else {
            self.out_pts.0.push(out_pt);
            self.out_pts.0.len() as Ptr - 1
        }
    }

    fn dispose_out_pt(&mut self, pt: Ptr) {
        self.out_pts[pt].next = self.out_pts_free;
        self.out_pts_free = pt;
    }

    fn dispose_out_pts(&mut self, pp: Ptr) {
        if pp != NULL {
            let last = self.out_pts[pp].prev;
            self.out_pts[last].next = self.out_pts_free;
            self.out_pts_free = pp;
        }
    }

    fn dispose_all_out_recs(&mut self) {
        self.out_pts.0.clear();
        self.out_pts_free = NULL;
        self.poly_outs.0.clear();
    }

    /// Fill types of the edge's own polygons and of the opposite ones.
    #[inline]
    fn fill_types(&self, edge: Ptr) -> (PolyFillType, PolyFillType) {
        match self.edges[edge].poly_typ {
            PolyType::Subject => (self.subj_fill_type, self.clip_fill_type),
            PolyType::Clip => (self.clip_fill_type, self.subj_fill_type),
        }
    }

    fn is_even_odd_fill_type(&self, edge: Ptr) -> bool {
        self.fill_types(edge).0 == PolyFillType::EvenOdd
    }

    fn is_even_odd_alt_fill_type(&self, edge: Ptr) -> bool {
        self.fill_types(edge).1 == PolyFillType::EvenOdd
    }

    fn set_winding_count(&mut self, edge: Ptr) {
        let edges = &self.edges;
        let TEdge {
            poly_typ,
            wind_delta,
            ..
        } = edges[edge];
        let mut e = edges[edge].prev_in_ael;
        // Find the edge of the same polytype that immediately preceeds 'edge' in AEL.
        while e != NULL && (edges[e].poly_typ != poly_typ || edges[e].wind_delta == 0) {
            e = edges[e].prev_in_ael;
        }
        let own = if wind_delta == 0 { 1 } else { wind_delta };
        let wind_cnt;
        let mut wind_cnt2;
        if e == NULL {
            wind_cnt = own;
            wind_cnt2 = 0;
            e = self.active_edges; // ie get ready to calc wind_cnt2
        } else {
            let prev = &edges[e];
            if wind_delta == 0 && self.clip_type != ClipType::Union {
                wind_cnt = 1;
            } else if self.is_even_odd_fill_type(edge) {
                if wind_delta == 0 {
                    // Are we inside a subj polygon?
                    let mut inside = true;
                    let mut e2 = prev.prev_in_ael;
                    while e2 != NULL {
                        if edges[e2].poly_typ == prev.poly_typ && edges[e2].wind_delta != 0 {
                            inside = !inside;
                        }
                        e2 = edges[e2].prev_in_ael;
                    }
                    wind_cnt = if inside { 0 } else { 1 };
                } else {
                    wind_cnt = wind_delta;
                }
            } else if prev.wind_cnt * prev.wind_delta < 0 {
                // Prev edge is 'decreasing' WindCount (WC) toward zero
                // so we're outside the previous polygon.
                wind_cnt = if prev.wind_cnt.abs() > 1 {
                    // Outside prev poly but still inside another.
                    // When reversing direction of prev poly use the same WC,
                    // otherwise continue to 'decrease' WC.
                    if prev.wind_delta * wind_delta < 0 {
                        prev.wind_cnt
                    } else {
                        prev.wind_cnt + wind_delta
                    }
                } else {
                    // Now outside all polys of same polytype so set own WC.
                    own
                };
            } else {
                // Prev edge is 'increasing' WindCount (WC) away from zero
                // so we're inside the previous polygon.
                wind_cnt = if wind_delta == 0 {
                    if prev.wind_cnt < 0 {
                        prev.wind_cnt - 1
                    } else {
                        prev.wind_cnt + 1
                    }
                } else if prev.wind_delta * wind_delta < 0 {
                    prev.wind_cnt
                } else {
                    prev.wind_cnt + wind_delta
                };
            }
            wind_cnt2 = prev.wind_cnt2;
            e = prev.next_in_ael;
        }

        if self.is_even_odd_alt_fill_type(edge) {
            while e != edge {
                if edges[e].wind_delta != 0 {
                    wind_cnt2 = i32::from(wind_cnt2 == 0);
                }
                e = edges[e].next_in_ael;
            }
        } else {
            while e != edge {
                wind_cnt2 += edges[e].wind_delta;
                e = edges[e].next_in_ael;
            }
        }
        let edge = &mut self.edges[edge];
        edge.wind_cnt = wind_cnt;
        edge.wind_cnt2 = wind_cnt2;
    }

    fn is_contributing(&self, edge: Ptr) -> bool {
        use PolyFillType::{EvenOdd, NonZero, Positive};
        let (pft, pft2) = self.fill_types(edge);
        let TEdge {
            poly_typ,
            wind_delta,
            wind_cnt,
            wind_cnt2,
            ..
        } = self.edges[edge];
        let on_boundary = match pft {
            // Return false if a subj line has been flagged as inside a subj polygon.
            EvenOdd => wind_delta != 0 || wind_cnt == 1,
            _ => filled(wind_cnt, pft) == 1,
        };
        if !on_boundary {
            return false;
        }
        let inside_other = match pft2 {
            EvenOdd | NonZero => wind_cnt2 != 0,
            Positive => wind_cnt2 > 0,
            _ => wind_cnt2 < 0,
        };
        match self.clip_type {
            ClipType::Intersection => inside_other,
            ClipType::Union => !inside_other,
            ClipType::Difference => inside_other == (poly_typ == PolyType::Clip),
            // XOr always contributing unless open.
            ClipType::Xor => wind_delta != 0 || !inside_other,
        }
    }

    fn add_local_min_poly(&mut self, e1: Ptr, e2: Ptr, pt: P) -> Ptr {
        // The edge that becomes the left one owns the new point.
        let (e, other) = if is_horizontal(&self.edges[e2]) || self.edges[e1].dx > self.edges[e2].dx
        {
            (e1, e2)
        } else {
            (e2, e1)
        };
        let result = self.add_out_pt(e, pt);
        self.edges[other].out_idx = self.edges[e].out_idx;
        self.edges[e].side = EdgeSide::Left;
        self.edges[other].side = EdgeSide::Right;
        let mut prev_e = self.edges[e].prev_in_ael;
        if prev_e == other {
            prev_e = self.edges[other].prev_in_ael;
        }
        if prev_e != NULL {
            let (edge, prev) = (&self.edges[e], &self.edges[prev_e]);
            if prev.out_idx >= 0
                && top_x(prev, pt.y()) == top_x(edge, pt.y())
                && slopes_equal_edges(edge, prev)
                && edge.wind_delta != 0
                && prev.wind_delta != 0
            {
                let off_pt = edge.top;
                let out_pt = self.add_out_pt(prev_e, pt);
                self.joins.push(Join {
                    out_pt1: result,
                    out_pt2: out_pt,
                    off_pt,
                });
            }
        }
        result
    }

    fn add_local_max_poly(&mut self, e1: Ptr, e2: Ptr, pt: P) {
        self.add_out_pt(e1, pt);
        if self.edges[e2].wind_delta == 0 {
            self.add_out_pt(e2, pt);
        }
        let (idx1, idx2) = (self.edges[e1].out_idx, self.edges[e2].out_idx);
        if idx1 == idx2 {
            self.edges[e1].out_idx = UNASSIGNED;
            self.edges[e2].out_idx = UNASSIGNED;
        } else if idx1 < idx2 {
            self.append_polygon(e1, e2);
        } else {
            self.append_polygon(e2, e1);
        }
    }

    fn add_edge_to_sel(&mut self, edge: Ptr) {
        // SEL pointers are reused to build a list of horizontal edges, in any order.
        let head = self.sorted_edges;
        self.edges[edge].prev_in_sel = NULL;
        self.edges[edge].next_in_sel = head;
        if head != NULL {
            self.edges[head].prev_in_sel = edge;
        }
        self.sorted_edges = edge;
    }

    fn copy_ael_to_sel(&mut self) {
        let mut e = self.active_edges;
        self.sorted_edges = e;
        while e != NULL {
            let edge = &mut self.edges[e];
            edge.prev_in_sel = edge.prev_in_ael;
            edge.next_in_sel = edge.next_in_ael;
            e = edge.next_in_ael;
        }
    }

    fn insert_local_minima_into_ael(&mut self, bot_y: i32) {
        while let Some(&LocalMinimum {
            y,
            left_bound: lb,
            right_bound: rb,
        }) = self.minima_list.last()
        {
            if y != bot_y {
                break;
            }
            self.minima_list.pop();

            let mut op1 = NULL;
            if lb == NULL || rb == NULL {
                let bound = if lb == NULL { rb } else { lb };
                self.insert_edge_into_ael(bound, NULL);
                self.set_winding_count(bound);
                if self.is_contributing(bound) {
                    self.add_out_pt(bound, self.edges[bound].bot);
                }
                if rb == NULL {
                    self.scanbeam.push(self.edges[lb].top.y());
                }
            } else {
                self.insert_edge_into_ael(lb, NULL);
                self.insert_edge_into_ael(rb, lb);
                self.set_winding_count(lb);
                self.edges[rb].wind_cnt = self.edges[lb].wind_cnt;
                self.edges[rb].wind_cnt2 = self.edges[lb].wind_cnt2;
                if self.is_contributing(lb) {
                    op1 = self.add_local_min_poly(lb, rb, self.edges[lb].bot);
                }
                self.scanbeam.push(self.edges[lb].top.y());
            }

            if rb != NULL {
                if is_horizontal(&self.edges[rb]) {
                    self.add_edge_to_sel(rb);
                } else {
                    self.scanbeam.push(self.edges[rb].top.y());
                }
            }
            if lb == NULL || rb == NULL {
                continue;
            }

            // If any output polygons share an edge, they'll need joining later.
            let edge = &self.edges[rb];
            if op1 != NULL && is_horizontal(edge) && edge.wind_delta != 0 {
                for jr in &self.ghost_joins {
                    // If the horizontal rb and a 'ghost' horizontal overlap, then convert
                    // the 'ghost' join to a real join ready for later.
                    if horz_segments_overlap(
                        self.out_pts[jr.out_pt1].pt.x(),
                        jr.off_pt.x(),
                        edge.bot.x(),
                        edge.top.x(),
                    ) {
                        self.joins.push(Join {
                            out_pt2: op1,
                            ..*jr
                        });
                    }
                }
            }

            let edge = &self.edges[lb];
            let prev = edge.prev_in_ael;
            if edge.out_idx >= 0
                && prev != NULL
                && self.edges[prev].curr.x() == edge.bot.x()
                && self.edges[prev].out_idx >= 0
                && slopes_equal_edges(&self.edges[prev], edge)
                && edge.wind_delta != 0
                && self.edges[prev].wind_delta != 0
            {
                let (pt, off_pt) = (edge.bot, edge.top);
                let op2 = self.add_out_pt(prev, pt);
                self.joins.push(Join {
                    out_pt1: op1,
                    out_pt2: op2,
                    off_pt,
                });
            }

            if self.edges[lb].next_in_ael != rb {
                let edge = &self.edges[rb];
                let prev = edge.prev_in_ael;
                if edge.out_idx >= 0
                    && self.edges[prev].out_idx >= 0
                    && slopes_equal_edges(&self.edges[prev], edge)
                    && edge.wind_delta != 0
                    && self.edges[prev].wind_delta != 0
                {
                    let (pt, off_pt) = (edge.bot, edge.top);
                    let op2 = self.add_out_pt(prev, pt);
                    self.joins.push(Join {
                        out_pt1: op1,
                        out_pt2: op2,
                        off_pt,
                    });
                }

                let mut e = self.edges[lb].next_in_ael;
                while e != NULL && e != rb {
                    // nb: For calculating winding counts etc, intersect_edges() assumes
                    // that param1 will be to the Right of param2 ABOVE the intersection.
                    let mut pt = self.edges[lb].curr;
                    self.intersect_edges(rb, e, &mut pt);
                    self.edges[lb].curr = pt;
                    e = self.edges[e].next_in_ael;
                }
            }
        }
    }

    fn delete_from_ael(&mut self, e: Ptr) {
        let (prev, next) = (self.edges[e].prev_in_ael, self.edges[e].next_in_ael);
        if prev == NULL && next == NULL && e != self.active_edges {
            return; // already deleted
        }
        if prev != NULL {
            self.edges[prev].next_in_ael = next;
        } else {
            self.active_edges = next;
        }
        if next != NULL {
            self.edges[next].prev_in_ael = prev;
        }
        self.edges[e].next_in_ael = NULL;
        self.edges[e].prev_in_ael = NULL;
    }

    fn delete_from_sel(&mut self, e: Ptr) {
        let (prev, next) = (self.edges[e].prev_in_sel, self.edges[e].next_in_sel);
        if prev == NULL && next == NULL && e != self.sorted_edges {
            return; // already deleted
        }
        if prev != NULL {
            self.edges[prev].next_in_sel = next;
        } else {
            self.sorted_edges = next;
        }
        if next != NULL {
            self.edges[next].prev_in_sel = prev;
        }
        self.edges[e].next_in_sel = NULL;
        self.edges[e].prev_in_sel = NULL;
    }

    fn set_z(&mut self, pt: &mut P, e1: Ptr, e2: Ptr) {
        if !P::HAS_Z || pt.z() != 0 {
            return;
        }
        let Some(z_fill) = &mut self.z_fill else {
            return;
        };
        let (e1, e2) = (&self.edges[e1], &self.edges[e2]);
        for end in [&e1.bot, &e1.top, &e2.bot, &e2.top] {
            if pt == end {
                pt.set_z(end.z());
                return;
            }
        }
        z_fill(&e1.bot, &e1.top, &e2.bot, &e2.top, pt);
    }

    fn swap_sides(&mut self, e1: Ptr, e2: Ptr) {
        let side = self.edges[e1].side;
        self.edges[e1].side = self.edges[e2].side;
        self.edges[e2].side = side;
    }

    fn swap_poly_indexes(&mut self, e1: Ptr, e2: Ptr) {
        let out_idx = self.edges[e1].out_idx;
        self.edges[e1].out_idx = self.edges[e2].out_idx;
        self.edges[e2].out_idx = out_idx;
    }

    fn toggle_open_path(&mut self, line: Ptr, contributing: bool, pt: P) {
        self.add_out_pt(line, pt);
        if contributing {
            self.edges[line].out_idx = UNASSIGNED;
        }
    }

    fn intersect_edges(&mut self, e1: Ptr, e2: Ptr, pt: &mut P) {
        let e1_contributing = self.edges[e1].out_idx >= 0;
        let e2_contributing = self.edges[e2].out_idx >= 0;

        self.set_z(pt, e1, e2);
        let pt = *pt;

        let (a, b) = (self.edges[e1].wind_delta, self.edges[e2].wind_delta);
        let same_typ = self.edges[e1].poly_typ == self.edges[e2].poly_typ;
        // If either edge is on an OPEN path.
        if a == 0 || b == 0 {
            // Ignore subject-subject open path intersections.
            if a == 0 && b == 0 {
                return;
            }
            if same_typ && self.clip_type == ClipType::Union {
                // Intersecting a subj line with a subj poly.
                if a == 0 && e2_contributing {
                    self.toggle_open_path(e1, e1_contributing, pt);
                } else if b == 0 && e1_contributing {
                    self.toggle_open_path(e2, e2_contributing, pt);
                }
            } else if !same_typ {
                // Toggle subj open path out_idx on/off when Abs(clip.WndCnt) == 1.
                let toggles = |clip: &TEdge<P>| {
                    clip.wind_cnt.abs() == 1
                        && (self.clip_type != ClipType::Union || clip.wind_cnt2 == 0)
                };
                if a == 0 && toggles(&self.edges[e2]) {
                    self.toggle_open_path(e1, e1_contributing, pt);
                } else if b == 0 && toggles(&self.edges[e1]) {
                    self.toggle_open_path(e2, e2_contributing, pt);
                }
            }
            return;
        }

        // Update winding counts, assuming that e1 will be to the Right of e2 ABOVE the
        // intersection.
        if same_typ {
            let (c1, c2) = (self.edges[e1].wind_cnt, self.edges[e2].wind_cnt);
            if self.is_even_odd_fill_type(e1) {
                self.edges[e1].wind_cnt = c2;
                self.edges[e2].wind_cnt = c1;
            } else {
                self.edges[e1].wind_cnt = if c1 + b == 0 { -c1 } else { c1 + b };
                self.edges[e2].wind_cnt = if c2 - a == 0 { -c2 } else { c2 - a };
            }
        } else {
            let (c1, c2) = (self.edges[e1].wind_cnt2, self.edges[e2].wind_cnt2);
            self.edges[e1].wind_cnt2 = if self.is_even_odd_fill_type(e2) {
                i32::from(c1 == 0)
            } else {
                c1 + b
            };
            self.edges[e2].wind_cnt2 = if self.is_even_odd_fill_type(e1) {
                i32::from(c2 == 0)
            } else {
                c2 - a
            };
        }

        let (e1_fill_type, e1_fill_type2) = self.fill_types(e1);
        let (e2_fill_type, e2_fill_type2) = self.fill_types(e2);
        let e1_wc = filled(self.edges[e1].wind_cnt, e1_fill_type);
        let e2_wc = filled(self.edges[e2].wind_cnt, e2_fill_type);
        let e1_edge = e1_wc == 0 || e1_wc == 1;
        let e2_edge = e2_wc == 0 || e2_wc == 1;

        if e1_contributing && e2_contributing {
            if !e1_edge || !e2_edge || (!same_typ && self.clip_type != ClipType::Xor) {
                self.add_local_max_poly(e1, e2, pt);
            } else {
                self.add_out_pt(e1, pt);
                self.add_out_pt(e2, pt);
                self.swap_sides(e1, e2);
                self.swap_poly_indexes(e1, e2);
            }
        } else if e1_contributing {
            if e2_edge {
                self.add_out_pt(e1, pt);
                self.swap_sides(e1, e2);
                self.swap_poly_indexes(e1, e2);
            }
        } else if e2_contributing {
            if e1_edge {
                self.add_out_pt(e2, pt);
                self.swap_sides(e1, e2);
                self.swap_poly_indexes(e1, e2);
            }
        } else if e1_edge && e2_edge {
            // Neither edge is currently contributing.
            let e1_wc2 = filled(self.edges[e1].wind_cnt2, e1_fill_type2);
            let e2_wc2 = filled(self.edges[e2].wind_cnt2, e2_fill_type2);
            if !same_typ {
                self.add_local_min_poly(e1, e2, pt);
            } else if e1_wc == 1 && e2_wc == 1 {
                let both_inside = e1_wc2 > 0 && e2_wc2 > 0;
                let both_outside = e1_wc2 <= 0 && e2_wc2 <= 0;
                let starts = match self.clip_type {
                    ClipType::Intersection => both_inside,
                    ClipType::Union => both_outside,
                    ClipType::Difference => match self.edges[e1].poly_typ {
                        PolyType::Clip => both_inside,
                        PolyType::Subject => both_outside,
                    },
                    ClipType::Xor => true,
                };
                if starts {
                    self.add_local_min_poly(e1, e2, pt);
                }
            } else {
                self.swap_sides(e1, e2);
            }
        }
    }

    fn set_hole_state(&mut self, e: Ptr, outrec: Ptr) {
        let mut is_hole = false;
        let mut e2 = self.edges[e].prev_in_ael;
        while e2 != NULL {
            let edge = &self.edges[e2];
            if edge.out_idx >= 0 && edge.wind_delta != 0 {
                is_hole = !is_hole;
                if self.poly_outs[outrec].first_left == NULL {
                    self.poly_outs[outrec].first_left = edge.out_idx as Ptr;
                }
            }
            e2 = edge.prev_in_ael;
        }
        if is_hole {
            self.poly_outs[outrec].is_hole = true;
        }
    }

    /// Works out which polygon fragment has the correct hole state.
    fn get_lowermost_rec(&mut self, out_rec1: Ptr, out_rec2: Ptr) -> Ptr {
        for rec in [out_rec1, out_rec2] {
            let rec = &mut self.poly_outs[rec];
            if rec.bottom_pt == NULL {
                rec.bottom_pt = get_bottom_pt(&self.out_pts, rec.pts);
            }
        }
        let out_pt1 = self.poly_outs[out_rec1].bottom_pt;
        let out_pt2 = self.poly_outs[out_rec2].bottom_pt;
        let (op1, op2) = (&self.out_pts[out_pt1], &self.out_pts[out_pt2]);
        let first = if op1.pt.y() != op2.pt.y() {
            op1.pt.y() > op2.pt.y()
        } else if op1.pt.x() != op2.pt.x() {
            op1.pt.x() < op2.pt.x()
        } else if op1.next == out_pt1 {
            false
        } else if op2.next == out_pt2 {
            true
        } else {
            first_is_bottom_pt(&self.out_pts, out_pt1, out_pt2)
        };
        if first { out_rec1 } else { out_rec2 }
    }

    fn param1_right_of_param2(&self, mut out_rec1: Ptr, out_rec2: Ptr) -> bool {
        loop {
            out_rec1 = self.poly_outs[out_rec1].first_left;
            if out_rec1 == out_rec2 {
                return true;
            }
            if out_rec1 == NULL {
                return false;
            }
        }
    }

    /// The fragment that decides `is_hole` and `first_left` when two rings merge.
    fn hole_state_rec(&mut self, out_rec1: Ptr, out_rec2: Ptr) -> Ptr {
        if self.param1_right_of_param2(out_rec1, out_rec2) {
            out_rec2
        } else if self.param1_right_of_param2(out_rec2, out_rec1) {
            out_rec1
        } else {
            self.get_lowermost_rec(out_rec1, out_rec2)
        }
    }

    fn get_out_rec(&self, idx: i32) -> Ptr {
        let mut outrec = idx as Ptr;
        while outrec != self.poly_outs[outrec].idx as Ptr {
            outrec = self.poly_outs[outrec].idx as Ptr;
        }
        outrec
    }

    fn append_polygon(&mut self, e1: Ptr, e2: Ptr) {
        let ok_idx = self.edges[e1].out_idx;
        let obsolete_idx = self.edges[e2].out_idx;
        let (out_rec1, out_rec2) = (ok_idx as Ptr, obsolete_idx as Ptr);
        let hole_state_rec = self.hole_state_rec(out_rec1, out_rec2);

        // Join e2 poly onto e1 poly and delete pointers to e2.
        let pts = &mut self.out_pts;
        let p1_lft = self.poly_outs[out_rec1].pts;
        let p1_rt = pts[p1_lft].prev;
        let p2_lft = self.poly_outs[out_rec2].pts;
        let p2_rt = pts[p2_lft].prev;
        let side = if self.edges[e1].side == EdgeSide::Left {
            if self.edges[e2].side == EdgeSide::Left {
                // z y x a b c
                reverse_poly_pt_links(pts, p2_lft);
                pts[p2_lft].next = p1_lft;
                pts[p1_lft].prev = p2_lft;
                pts[p1_rt].next = p2_rt;
                pts[p2_rt].prev = p1_rt;
                self.poly_outs[out_rec1].pts = p2_rt;
            } else {
                // x y z a b c
                pts[p2_rt].next = p1_lft;
                pts[p1_lft].prev = p2_rt;
                pts[p2_lft].prev = p1_rt;
                pts[p1_rt].next = p2_lft;
                self.poly_outs[out_rec1].pts = p2_lft;
            }
            EdgeSide::Left
        } else {
            if self.edges[e2].side == EdgeSide::Right {
                // a b c z y x
                reverse_poly_pt_links(pts, p2_lft);
                pts[p1_rt].next = p2_rt;
                pts[p2_rt].prev = p1_rt;
                pts[p2_lft].next = p1_lft;
                pts[p1_lft].prev = p2_lft;
            } else {
                // a b c x y z
                pts[p1_rt].next = p2_lft;
                pts[p2_lft].prev = p1_rt;
                pts[p1_lft].prev = p2_rt;
                pts[p2_rt].next = p1_lft;
            }
            EdgeSide::Right
        };

        self.poly_outs[out_rec1].bottom_pt = NULL;
        if hole_state_rec == out_rec2 {
            let OutRec {
                first_left,
                is_hole,
                ..
            } = self.poly_outs[out_rec2];
            if first_left != out_rec1 {
                self.poly_outs[out_rec1].first_left = first_left;
            }
            self.poly_outs[out_rec1].is_hole = is_hole;
        }
        let idx = self.poly_outs[out_rec1].idx;
        let rec2 = &mut self.poly_outs[out_rec2];
        rec2.pts = NULL;
        rec2.bottom_pt = NULL;
        rec2.first_left = out_rec1;

        self.edges[e1].out_idx = UNASSIGNED; // nb: safe, we only get here via add_local_max_poly
        self.edges[e2].out_idx = UNASSIGNED;

        let mut e = self.active_edges;
        while e != NULL {
            let edge = &mut self.edges[e];
            if edge.out_idx == obsolete_idx {
                edge.out_idx = ok_idx;
                edge.side = side;
                break;
            }
            e = edge.next_in_ael;
        }
        self.poly_outs[out_rec2].idx = idx;
    }

    fn create_out_rec(&mut self) -> Ptr {
        let idx = self.poly_outs.0.len() as Ptr;
        self.poly_outs.0.push(OutRec {
            idx: idx as i32,
            is_hole: false,
            is_open: false,
            first_left: NULL,
            poly_nd: NULL,
            pts: NULL,
            bottom_pt: NULL,
        });
        idx
    }

    fn add_out_pt(&mut self, e: Ptr, pt: P) -> Ptr {
        let TEdge {
            out_idx,
            side,
            wind_delta,
            ..
        } = self.edges[e];
        if out_idx < 0 {
            let out_rec = self.create_out_rec();
            let idx = out_rec as i32;
            // A new ring starts with one point linked to itself.
            let new_op = self.allocate_out_pt(OutPt {
                idx,
                pt,
                next: NULL,
                prev: NULL,
            });
            self.out_pts[new_op].next = new_op;
            self.out_pts[new_op].prev = new_op;
            self.poly_outs[out_rec].is_open = wind_delta == 0;
            self.poly_outs[out_rec].pts = new_op;
            if wind_delta != 0 {
                self.set_hole_state(e, out_rec);
            }
            self.edges[e].out_idx = idx;
            new_op
        } else {
            let OutRec { idx, pts: op, .. } = self.poly_outs[out_idx as Ptr];
            // OutRec.pts is the 'Left-most' point & OutRec.pts.prev is the 'Right-most'.
            let to_front = side == EdgeSide::Left;
            let prev = self.out_pts[op].prev;
            let end = if to_front { op } else { prev };
            if self.out_pts[end].pt == pt {
                return end;
            }
            let new_op = self.allocate_out_pt(OutPt {
                idx,
                pt,
                next: op,
                prev,
            });
            self.out_pts[prev].next = new_op;
            self.out_pts[op].prev = new_op;
            if to_front {
                self.poly_outs[out_idx as Ptr].pts = new_op;
            }
            new_op
        }
    }

    fn get_last_out_pt(&self, e: Ptr) -> Ptr {
        let edge = &self.edges[e];
        let pts = self.poly_outs[edge.out_idx as Ptr].pts;
        if edge.side == EdgeSide::Left {
            pts
        } else {
            self.out_pts[pts].prev
        }
    }

    fn process_horizontals(&mut self) -> Attempt<()> {
        while self.sorted_edges != NULL {
            let horz_edge = self.sorted_edges;
            self.delete_from_sel(horz_edge);
            self.process_horizontal(horz_edge)?;
        }
        Ok(())
    }

    fn is_maxima(&self, e: Ptr, y: i32) -> bool {
        self.edges[e].top.y() == y && self.edges[e].next_in_lml == NULL
    }

    fn is_intermediate(&self, e: Ptr, y: i32) -> bool {
        self.edges[e].top.y() == y && self.edges[e].next_in_lml != NULL
    }

    fn get_maxima_pair(&self, e: Ptr) -> Ptr {
        let edge = &self.edges[e];
        let pairs =
            |other: Ptr| self.edges[other].top == edge.top && self.edges[other].next_in_lml == NULL;
        let result = if pairs(edge.next) {
            edge.next
        } else if pairs(edge.prev) {
            edge.prev
        } else {
            return NULL;
        };
        let pair = &self.edges[result];
        if pair.out_idx == SKIP
            // Result is false if both next_in_ael & prev_in_ael are nil & not horizontal.
            || (pair.next_in_ael == pair.prev_in_ael && !is_horizontal(pair))
        {
            return NULL;
        }
        result
    }

    fn swap_positions_in_ael(&mut self, edge1: Ptr, edge2: Ptr) {
        let edges = &mut self.edges;
        let (next1, prev1) = (edges[edge1].next_in_ael, edges[edge1].prev_in_ael);
        let (next2, prev2) = (edges[edge2].next_in_ael, edges[edge2].prev_in_ael);
        // Check that one or other edge hasn't already been removed from AEL.
        if next1 == prev1 || next2 == prev2 {
            return;
        }
        let mut link = |prev: Ptr, next: Ptr| {
            if prev != NULL {
                edges[prev].next_in_ael = next;
            }
            if next != NULL {
                edges[next].prev_in_ael = prev;
            }
        };
        if next1 == edge2 {
            link(edge1, next2);
            link(prev1, edge2);
            link(edge2, edge1);
        } else if next2 == edge1 {
            link(edge2, next1);
            link(prev2, edge1);
            link(edge1, edge2);
        } else {
            link(edge1, next2);
            link(prev2, edge1);
            link(edge2, next1);
            link(prev1, edge2);
        }
        if edges[edge1].prev_in_ael == NULL {
            self.active_edges = edge1;
        } else if edges[edge2].prev_in_ael == NULL {
            self.active_edges = edge2;
        }
    }

    fn swap_positions_in_sel(&mut self, edge1: Ptr, edge2: Ptr) {
        let edges = &mut self.edges;
        let (next1, prev1) = (edges[edge1].next_in_sel, edges[edge1].prev_in_sel);
        let (next2, prev2) = (edges[edge2].next_in_sel, edges[edge2].prev_in_sel);
        if (next1 == NULL && prev1 == NULL) || (next2 == NULL && prev2 == NULL) {
            return;
        }
        let mut link = |prev: Ptr, next: Ptr| {
            if prev != NULL {
                edges[prev].next_in_sel = next;
            }
            if next != NULL {
                edges[next].prev_in_sel = prev;
            }
        };
        if next1 == edge2 {
            link(edge1, next2);
            link(prev1, edge2);
            link(edge2, edge1);
        } else if next2 == edge1 {
            link(edge2, next1);
            link(prev2, edge1);
            link(edge1, edge2);
        } else {
            link(edge1, next2);
            link(prev2, edge1);
            link(edge2, next1);
            link(prev1, edge2);
        }
        if edges[edge1].prev_in_sel == NULL {
            self.sorted_edges = edge1;
        } else if edges[edge2].prev_in_sel == NULL {
            self.sorted_edges = edge2;
        }
    }

    /// Joins `op1` with every pending horizontal that overlaps `horz_edge`.
    fn join_overlapping_horizontals(&mut self, horz_edge: Ptr, op1: Ptr) {
        let (bot_x, top_x) = (self.edges[horz_edge].bot.x(), self.edges[horz_edge].top.x());
        let mut e = self.sorted_edges;
        while e != NULL {
            let next_horz = &self.edges[e];
            if next_horz.out_idx >= 0
                && horz_segments_overlap(bot_x, top_x, next_horz.bot.x(), next_horz.top.x())
            {
                let op2 = self.get_last_out_pt(e);
                self.joins.push(Join {
                    out_pt1: op2,
                    out_pt2: op1,
                    off_pt: next_horz.top,
                });
            }
            e = next_horz.next_in_sel;
        }
    }

    fn process_horizontal(&mut self, mut horz_edge: Ptr) -> Attempt<()> {
        use Direction::{LeftToRight, RightToLeft};
        let out_idx = self.edges[horz_edge].out_idx;
        let is_open = out_idx >= 0 && self.poly_outs[out_idx as Ptr].is_open;
        let (mut dir, mut horz_left, mut horz_right) = get_horz_direction(&self.edges[horz_edge]);

        let mut last_horz = horz_edge;
        loop {
            let next = self.edges[last_horz].next_in_lml;
            if next == NULL || !is_horizontal(&self.edges[next]) {
                break;
            }
            last_horz = next;
        }
        let max_pair = if self.edges[last_horz].next_in_lml == NULL {
            self.get_maxima_pair(last_horz)
        } else {
            NULL
        };

        // `max_it` walks the maxima forwards, `max_rit` counts the ones left to walk
        // backwards. Only the one of the first direction is set up in Clipper; the bounds
        // of a closed path never turn back within consecutive horizontals.
        let maxima = std::mem::take(&mut self.maxima);
        let mut max_it = maxima.len();
        let mut max_rit = 0;
        let (bot_x, last_x) = (self.edges[horz_edge].bot.x(), self.edges[last_horz].top.x());
        if dir == LeftToRight {
            max_it = maxima
                .iter()
                .position(|&x| x > bot_x)
                .unwrap_or(maxima.len());
            if max_it < maxima.len() && maxima[max_it] >= last_x {
                max_it = maxima.len();
            }
        } else {
            max_rit = maxima
                .iter()
                .rposition(|&x| x <= bot_x)
                .map_or(0, |i| i + 1);
            if max_rit > 0 && maxima[max_rit - 1] <= last_x {
                max_rit = 0;
            }
        }

        let mut op1 = NULL;
        // Loop through consec. horizontal edges.
        loop {
            let is_last_horz = horz_edge == last_horz;
            let mut e = if dir == LeftToRight {
                self.edges[horz_edge].next_in_ael
            } else {
                self.edges[horz_edge].prev_in_ael
            };
            while e != NULL {
                // This code block inserts extra coords into horizontal edges (in output
                // polygons) wherever maxima touch these horizontal edges. This helps
                // 'simplifying' polygons (ie if the Simplify property is set).
                let curr_x = self.edges[e].curr.x();
                if dir == LeftToRight {
                    while max_it < maxima.len() && maxima[max_it] < curr_x {
                        if self.edges[horz_edge].out_idx >= 0 && !is_open {
                            let y = self.edges[horz_edge].bot.y();
                            self.add_out_pt(horz_edge, P::new(maxima[max_it], y));
                        }
                        max_it += 1;
                    }
                } else {
                    while max_rit > 0 && maxima[max_rit - 1] > curr_x {
                        if self.edges[horz_edge].out_idx >= 0 && !is_open {
                            let y = self.edges[horz_edge].bot.y();
                            self.add_out_pt(horz_edge, P::new(maxima[max_rit - 1], y));
                        }
                        max_rit -= 1;
                    }
                }

                if (dir == LeftToRight && curr_x > horz_right)
                    || (dir == RightToLeft && curr_x < horz_left)
                {
                    break;
                }

                // Also break if we've got to the end of an intermediate horizontal edge.
                // nb: Smaller Dx's are to the right of larger Dx's ABOVE the horizontal.
                let next_in_lml = self.edges[horz_edge].next_in_lml;
                if curr_x == self.edges[horz_edge].top.x()
                    && next_in_lml != NULL
                    && self.edges[e].dx < self.edges[next_in_lml].dx
                {
                    break;
                }

                if self.edges[horz_edge].out_idx >= 0 && !is_open {
                    // note: may be done multiple times
                    op1 = self.add_out_pt(horz_edge, self.edges[e].curr);
                    self.join_overlapping_horizontals(horz_edge, op1);
                    let off_pt = self.edges[horz_edge].bot;
                    self.ghost_joins.push(Join {
                        out_pt1: op1,
                        out_pt2: NULL,
                        off_pt,
                    });
                }

                // OK, so far we're still in range of the horizontal edge but make sure
                // we're at the last of consec. horizontals when matching with max_pair.
                if e == max_pair && is_last_horz {
                    if self.edges[horz_edge].out_idx >= 0 {
                        self.add_local_max_poly(horz_edge, max_pair, self.edges[horz_edge].top);
                    }
                    self.delete_from_ael(horz_edge);
                    self.delete_from_ael(max_pair);
                    self.maxima = maxima;
                    return Ok(());
                }

                let mut pt = P::new(curr_x, self.edges[horz_edge].curr.y());
                let e_next = if dir == LeftToRight {
                    self.intersect_edges(horz_edge, e, &mut pt);
                    self.edges[e].next_in_ael
                } else {
                    self.intersect_edges(e, horz_edge, &mut pt);
                    self.edges[e].prev_in_ael
                };
                self.swap_positions_in_ael(horz_edge, e);
                e = e_next;
            }

            // Break out of loop if horz_edge.next_in_lml is not also horizontal.
            let next_in_lml = self.edges[horz_edge].next_in_lml;
            if next_in_lml == NULL || !is_horizontal(&self.edges[next_in_lml]) {
                break;
            }
            horz_edge = self.update_edge_into_ael(horz_edge)?;
            if self.edges[horz_edge].out_idx >= 0 {
                self.add_out_pt(horz_edge, self.edges[horz_edge].bot);
            }
            (dir, horz_left, horz_right) = get_horz_direction(&self.edges[horz_edge]);
        }
        self.maxima = maxima;

        if self.edges[horz_edge].out_idx >= 0 && op1 == NULL {
            op1 = self.get_last_out_pt(horz_edge);
            self.join_overlapping_horizontals(horz_edge, op1);
            let off_pt = self.edges[horz_edge].top;
            self.ghost_joins.push(Join {
                out_pt1: op1,
                out_pt2: NULL,
                off_pt,
            });
        }

        if self.edges[horz_edge].next_in_lml != NULL {
            if self.edges[horz_edge].out_idx >= 0 {
                op1 = self.add_out_pt(horz_edge, self.edges[horz_edge].top);
                horz_edge = self.update_edge_into_ael(horz_edge)?;
                if self.edges[horz_edge].wind_delta == 0 {
                    return Ok(());
                }
                // nb: horz_edge is no longer horizontal here
                self.join_with_neighbour(horz_edge, op1);
            } else {
                self.update_edge_into_ael(horz_edge)?;
            }
        } else {
            if self.edges[horz_edge].out_idx >= 0 {
                self.add_out_pt(horz_edge, self.edges[horz_edge].top);
            }
            self.delete_from_ael(horz_edge);
        }
        Ok(())
    }

    /// If output polygons share an edge just promoted into the AEL, they'll need joining.
    fn join_with_neighbour(&mut self, e: Ptr, op: Ptr) {
        let edge = &self.edges[e];
        let shares = |other: Ptr| {
            other != NULL && {
                let o = &self.edges[other];
                o.curr.x() == edge.bot.x()
                    && o.curr.y() == edge.bot.y()
                    && o.out_idx >= 0
                    && o.curr.y() > o.top.y()
                    && slopes_equal_edges(edge, o)
                    && edge.wind_delta != 0
                    && o.wind_delta != 0
            }
        };
        let other = if shares(edge.prev_in_ael) {
            edge.prev_in_ael
        } else if shares(edge.next_in_ael) {
            edge.next_in_ael
        } else {
            return;
        };
        let (pt, off_pt) = (edge.bot, edge.top);
        let op2 = self.add_out_pt(other, pt);
        self.joins.push(Join {
            out_pt1: op,
            out_pt2: op2,
            off_pt,
        });
    }

    fn update_edge_into_ael(&mut self, e: Ptr) -> Attempt<Ptr> {
        let TEdge {
            next_in_lml: next,
            out_idx,
            side,
            wind_delta,
            wind_cnt,
            wind_cnt2,
            prev_in_ael,
            next_in_ael,
            ..
        } = self.edges[e];
        if next == NULL {
            return Err(ClipperException); // UpdateEdgeIntoAEL: invalid call
        }
        if prev_in_ael != NULL {
            self.edges[prev_in_ael].next_in_ael = next;
        } else {
            self.active_edges = next;
        }
        if next_in_ael != NULL {
            self.edges[next_in_ael].prev_in_ael = next;
        }
        let edge = &mut self.edges[next];
        edge.out_idx = out_idx;
        edge.side = side;
        edge.wind_delta = wind_delta;
        edge.wind_cnt = wind_cnt;
        edge.wind_cnt2 = wind_cnt2;
        edge.curr = edge.bot;
        edge.prev_in_ael = prev_in_ael;
        edge.next_in_ael = next_in_ael;
        if !is_horizontal(edge) {
            self.scanbeam.push(edge.top.y());
        }
        Ok(next)
    }

    fn process_intersections(&mut self, top_y: i32) -> Attempt<bool> {
        if self.active_edges == NULL {
            return Ok(true);
        }
        self.build_intersect_list(top_y);
        if self.intersect_list.is_empty() {
            return Ok(true);
        }
        if self.intersect_list.len() != 1 && !self.fixup_intersection_order() {
            return Ok(false);
        }
        let mut list = std::mem::take(&mut self.intersect_list);
        for node in &mut list {
            self.intersect_edges(node.edge1, node.edge2, &mut node.pt);
            self.swap_positions_in_ael(node.edge1, node.edge2);
        }
        list.clear();
        self.intersect_list = list;
        self.sorted_edges = NULL;
        Ok(true)
    }

    fn build_intersect_list(&mut self, top_y: i32) {
        let mut e = self.active_edges;
        self.sorted_edges = e;
        while e != NULL {
            let edge = &mut self.edges[e];
            edge.prev_in_sel = edge.prev_in_ael;
            edge.next_in_sel = edge.next_in_ael;
            edge.curr.set_x(top_x(edge, top_y));
            e = edge.next_in_ael;
        }

        // bubblesort
        loop {
            let mut is_modified = false;
            e = self.sorted_edges;
            loop {
                let e_next = self.edges[e].next_in_sel;
                if e_next == NULL {
                    break;
                }
                if self.edges[e].curr.x() > self.edges[e_next].curr.x() {
                    let pt = intersect_point(&self.edges[e], &self.edges[e_next]);
                    self.intersect_list.push(IntersectNode {
                        edge1: e,
                        edge2: e_next,
                        pt,
                    });
                    self.swap_positions_in_sel(e, e_next);
                    is_modified = true;
                } else {
                    e = e_next;
                }
            }
            let prev = self.edges[e].prev_in_sel;
            if prev == NULL {
                break;
            }
            self.edges[prev].next_in_sel = NULL;
            if !is_modified {
                break;
            }
        }
        self.sorted_edges = NULL; // important
    }

    fn edges_adjacent(&self, inode: &IntersectNode<P>) -> bool {
        let edge1 = &self.edges[inode.edge1];
        edge1.next_in_sel == inode.edge2 || edge1.prev_in_sel == inode.edge2
    }

    fn fixup_intersection_order(&mut self) -> bool {
        // Pre-condition: intersections are sorted Bottom-most first.
        // Now it's crucial that intersections are made only between adjacent edges,
        // so to ensure this the order of intersections may need adjusting.
        self.copy_ael_to_sel();
        std_sort(&mut self.intersect_list, |node1, node2| {
            node2.pt.y() < node1.pt.y()
        });

        let cnt = self.intersect_list.len();
        for i in 0..cnt {
            if !self.edges_adjacent(&self.intersect_list[i]) {
                let Some(j) = (i + 1..cnt).find(|&j| self.edges_adjacent(&self.intersect_list[j]))
                else {
                    return false;
                };
                self.intersect_list.swap(i, j);
            }
            let IntersectNode { edge1, edge2, .. } = self.intersect_list[i];
            self.swap_positions_in_sel(edge1, edge2);
        }
        true
    }

    fn do_maxima(&mut self, e: Ptr) -> Attempt<()> {
        let max_pair = self.get_maxima_pair(e);
        if max_pair == NULL {
            if self.edges[e].out_idx >= 0 {
                self.add_out_pt(e, self.edges[e].top);
            }
            self.delete_from_ael(e);
            return Ok(());
        }

        let mut e_next = self.edges[e].next_in_ael;
        while e_next != NULL && e_next != max_pair {
            let mut pt = self.edges[e].top;
            self.intersect_edges(e, e_next, &mut pt);
            self.edges[e].top = pt;
            self.swap_positions_in_ael(e, e_next);
            e_next = self.edges[e].next_in_ael;
        }

        let (idx, pair_idx) = (self.edges[e].out_idx, self.edges[max_pair].out_idx);
        let top = self.edges[e].top;
        if idx == UNASSIGNED && pair_idx == UNASSIGNED {
            self.delete_from_ael(e);
            self.delete_from_ael(max_pair);
        } else if idx >= 0 && pair_idx >= 0 {
            self.add_local_max_poly(e, max_pair, top);
            self.delete_from_ael(e);
            self.delete_from_ael(max_pair);
        } else if self.edges[e].wind_delta == 0 {
            for line in [e, max_pair] {
                if self.edges[line].out_idx >= 0 {
                    self.add_out_pt(line, top);
                    self.edges[line].out_idx = UNASSIGNED;
                }
                self.delete_from_ael(line);
            }
        } else {
            return Err(ClipperException); // DoMaxima error
        }
        Ok(())
    }

    fn process_edges_at_top_of_scanbeam(&mut self, top_y: i32) -> Attempt<()> {
        let mut e = self.active_edges;
        while e != NULL {
            // 1. Process maxima, treating them as if they're 'bent' horizontal edges,
            //    but exclude maxima with horizontal edges. nb: e can't be a horizontal.
            let is_maxima_edge = self.is_maxima(e, top_y) && {
                let max_pair = self.get_maxima_pair(e);
                max_pair == NULL || !is_horizontal(&self.edges[max_pair])
            };
            if is_maxima_edge {
                if self.strict_simple {
                    self.maxima.push(self.edges[e].top.x());
                }
                let prev = self.edges[e].prev_in_ael;
                self.do_maxima(e)?;
                e = if prev == NULL {
                    self.active_edges
                } else {
                    self.edges[prev].next_in_ael
                };
                continue;
            }

            // 2. Promote horizontal edges, otherwise update curr.
            if self.is_intermediate(e, top_y)
                && is_horizontal(&self.edges[self.edges[e].next_in_lml])
            {
                e = self.update_edge_into_ael(e)?;
                if self.edges[e].out_idx >= 0 {
                    self.add_out_pt(e, self.edges[e].bot);
                }
                self.add_edge_to_sel(e);
            } else {
                let edge = &mut self.edges[e];
                edge.curr.set_x(top_x(edge, top_y));
                edge.curr.set_y(top_y);
            }

            // When strictly simple and 'e' is being touched by another edge, then
            // make sure both edges have a vertex here.
            if self.strict_simple {
                let edge = &self.edges[e];
                let prev = edge.prev_in_ael;
                if edge.out_idx >= 0
                    && edge.wind_delta != 0
                    && prev != NULL
                    && self.edges[prev].out_idx >= 0
                    && self.edges[prev].curr.x() == edge.curr.x()
                    && self.edges[prev].wind_delta != 0
                {
                    let mut pt = edge.curr;
                    self.set_z(&mut pt, prev, e);
                    let op = self.add_out_pt(prev, pt);
                    let op2 = self.add_out_pt(e, pt);
                    // StrictlySimple (type-3) join
                    self.joins.push(Join {
                        out_pt1: op,
                        out_pt2: op2,
                        off_pt: pt,
                    });
                }
            }
            e = self.edges[e].next_in_ael;
        }

        // 3. Process horizontals at the Top of the scanbeam.
        self.maxima.sort_unstable();
        self.process_horizontals()?;
        self.maxima.clear();

        // 4. Promote intermediate vertices.
        e = self.active_edges;
        while e != NULL {
            if self.is_intermediate(e, top_y) {
                let mut op = NULL;
                if self.edges[e].out_idx >= 0 {
                    op = self.add_out_pt(e, self.edges[e].top);
                }
                e = self.update_edge_into_ael(e)?;
                if op != NULL {
                    self.join_with_neighbour(e, op);
                }
            }
            e = self.edges[e].next_in_ael;
        }
        Ok(())
    }

    fn fixup_out_polyline(&mut self, outrec: Ptr) {
        let mut pp = self.poly_outs[outrec].pts;
        let mut last_pp = self.out_pts[pp].prev;
        while pp != last_pp {
            pp = self.out_pts[pp].next;
            let OutPt { pt, next, prev, .. } = self.out_pts[pp];
            if pt == self.out_pts[prev].pt {
                if pp == last_pp {
                    last_pp = prev;
                }
                self.out_pts[prev].next = next;
                self.out_pts[next].prev = prev;
                self.dispose_out_pt(pp);
                pp = prev;
            }
        }
        if pp == self.out_pts[pp].prev {
            self.dispose_out_pts(pp);
            self.poly_outs[outrec].pts = NULL;
        }
    }

    /// Removes duplicate points and the middle vertices of consecutive parallel edges.
    fn fixup_out_polygon(&mut self, outrec: Ptr) {
        let mut last_ok = NULL;
        self.poly_outs[outrec].bottom_pt = NULL;
        let mut pp = self.poly_outs[outrec].pts;
        let preserve_col = self.preserve_collinear || self.strict_simple;
        loop {
            let OutPt { pt, next, prev, .. } = self.out_pts[pp];
            if prev == pp || prev == next {
                // Empty loop or a stick. Release the polygon.
                self.dispose_out_pts(pp);
                self.poly_outs[outrec].pts = NULL;
                return;
            }
            let (next_pt, prev_pt) = (self.out_pts[next].pt, self.out_pts[prev].pt);
            if pt == next_pt
                || pt == prev_pt
                || (slopes_equal_points(&prev_pt, &pt, &next_pt)
                    && (!preserve_col || !pt2_is_between_pt1_and_pt3(&prev_pt, &pt, &next_pt)))
            {
                last_ok = NULL;
                self.out_pts[prev].next = next;
                self.out_pts[next].prev = prev;
                self.dispose_out_pt(pp);
                pp = prev;
            } else if pp == last_ok {
                break;
            } else {
                if last_ok == NULL {
                    last_ok = pp;
                }
                pp = next;
            }
        }
        self.poly_outs[outrec].pts = pp;
    }

    /// The ring walked backwards from its last point, `cnt` points long.
    fn collect_path(&self, pts: Ptr, cnt: usize) -> Path<P> {
        let mut p = self.out_pts[pts].prev;
        let mut pg = Vec::with_capacity(cnt);
        for _ in 0..cnt {
            pg.push(self.out_pts[p].pt);
            p = self.out_pts[p].prev;
        }
        pg
    }

    fn build_result(&self, polys: &mut Paths<P>) {
        polys.reserve(self.poly_outs.0.len());
        for out_rec in &self.poly_outs.0 {
            if out_rec.pts == NULL {
                continue;
            }
            let cnt = point_count(&self.out_pts, out_rec.pts);
            if cnt >= 2 {
                polys.push(self.collect_path(out_rec.pts, cnt));
            }
        }
    }

    fn build_result2(&mut self, polytree: &mut PolyTree<P>) {
        polytree.clear();
        // Add each output polygon/contour to polytree.
        for i in 0..self.poly_outs.0.len() as Ptr {
            let OutRec {
                is_open,
                is_hole,
                pts,
                first_left,
                ..
            } = self.poly_outs[i];
            let cnt = point_count(&self.out_pts, pts);
            if cnt < if is_open { 2 } else { 3 } {
                // Ignore an invalid output loop or a polyline.
                continue;
            }
            // Skip OutRecs that (a) contain outermost polygons or
            // (b) already have the correct owner/child linkage.
            let mut orfl = first_left;
            while orfl != NULL
                && (self.poly_outs[orfl].is_hole == is_hole || self.poly_outs[orfl].pts == NULL)
            {
                orfl = self.poly_outs[orfl].first_left;
            }
            self.poly_outs[i].first_left = orfl;
            self.poly_outs[i].poly_nd = polytree.nodes.len() as Ptr;
            polytree.nodes.push(PolyNode {
                contour: self.collect_path(pts, cnt),
                is_open,
                ..PolyNode::default()
            });
        }

        // Fixup PolyNode links etc.
        for out_rec in &self.poly_outs.0 {
            if out_rec.poly_nd == NULL {
                continue;
            }
            let mut parent = None;
            if !out_rec.is_open && out_rec.first_left != NULL {
                let nd = self.poly_outs[out_rec.first_left].poly_nd;
                parent = (nd != NULL).then_some(nd as usize);
            }
            polytree.add_child(parent, out_rec.poly_nd as usize);
        }
    }

    fn insert_edge_into_ael(&mut self, edge: Ptr, mut start_edge: Ptr) {
        if self.active_edges == NULL {
            self.edges[edge].prev_in_ael = NULL;
            self.edges[edge].next_in_ael = NULL;
            self.active_edges = edge;
        } else if start_edge == NULL
            && e2_inserts_before_e1(&self.edges[self.active_edges], &self.edges[edge])
        {
            let head = self.active_edges;
            self.edges[edge].prev_in_ael = NULL;
            self.edges[edge].next_in_ael = head;
            self.edges[head].prev_in_ael = edge;
            self.active_edges = edge;
        } else {
            if start_edge == NULL {
                start_edge = self.active_edges;
            }
            let mut next = self.edges[start_edge].next_in_ael;
            while next != NULL && !e2_inserts_before_e1(&self.edges[next], &self.edges[edge]) {
                start_edge = next;
                next = self.edges[next].next_in_ael;
            }
            self.edges[edge].next_in_ael = next;
            if next != NULL {
                self.edges[next].prev_in_ael = edge;
            }
            self.edges[edge].prev_in_ael = start_edge;
            self.edges[start_edge].next_in_ael = edge;
        }
    }

    fn dup_out_pt(&mut self, out_pt: Ptr, insert_after: bool) -> Ptr {
        let OutPt {
            idx,
            pt,
            next,
            prev,
        } = self.out_pts[out_pt];
        let (prev, next) = if insert_after {
            (out_pt, next)
        } else {
            (prev, out_pt)
        };
        let result = self.allocate_out_pt(OutPt {
            idx,
            pt,
            next,
            prev,
        });
        self.out_pts[prev].next = result;
        self.out_pts[next].prev = result;
        result
    }

    /// Splits the ring at `pt` along the horizontal that leaves `op` in direction `dir`.
    fn cut_horizontal(
        &mut self,
        mut op: Ptr,
        dir: Direction,
        pt: P,
        discard_left: bool,
    ) -> [Ptr; 2] {
        let forward = dir == Direction::LeftToRight;
        // When discard_left, make sure we're AT or RIGHT of pt before duplicating op,
        // otherwise make sure we're AT or LEFT of pt.
        loop {
            let next = self.out_pts[op].next;
            let (here, there) = (self.out_pts[op].pt, self.out_pts[next].pt);
            let ordered = if forward {
                there.x() <= pt.x() && there.x() >= here.x()
            } else {
                there.x() >= pt.x() && there.x() <= here.x()
            };
            if !ordered || there.y() != pt.y() {
                break;
            }
            op = next;
        }
        if discard_left == forward && self.out_pts[op].pt.x() != pt.x() {
            op = self.out_pts[op].next;
        }
        let insert_after = discard_left != forward;
        let mut opb = self.dup_out_pt(op, insert_after);
        if self.out_pts[opb].pt != pt {
            op = opb;
            self.out_pts[op].pt = pt;
            opb = self.dup_out_pt(op, insert_after);
        }
        [op, opb]
    }

    fn link(&mut self, prev: Ptr, next: Ptr) {
        self.out_pts[prev].next = next;
        self.out_pts[next].prev = prev;
    }

    fn join_horz(
        &mut self,
        op1: Ptr,
        op1b: Ptr,
        op2: Ptr,
        op2b: Ptr,
        pt: P,
        discard_left: bool,
    ) -> bool {
        let direction = |a: Ptr, b: Ptr| {
            if self.out_pts[a].pt.x() > self.out_pts[b].pt.x() {
                Direction::RightToLeft
            } else {
                Direction::LeftToRight
            }
        };
        let (dir1, dir2) = (direction(op1, op1b), direction(op2, op2b));
        if dir1 == dir2 {
            return false;
        }
        let [op1, op1b] = self.cut_horizontal(op1, dir1, pt, discard_left);
        let [op2, op2b] = self.cut_horizontal(op2, dir2, pt, discard_left);
        if (dir1 == Direction::LeftToRight) == discard_left {
            self.link(op2, op1);
            self.link(op1b, op2b);
        } else {
            self.link(op1, op2);
            self.link(op2b, op1b);
        }
        true
    }

    /// Reconnects two rings (or splits one) at a vertex both of them pass.
    fn cross_link(&mut self, j: &mut Join<P>, op1: Ptr, op2: Ptr, reverse1: bool) -> bool {
        let op1b = self.dup_out_pt(op1, !reverse1);
        let op2b = self.dup_out_pt(op2, reverse1);
        if reverse1 {
            self.link(op2, op1);
            self.link(op1b, op2b);
        } else {
            self.link(op1, op2);
            self.link(op2b, op1b);
        }
        j.out_pt1 = op1;
        j.out_pt2 = op1b;
        true
    }

    /// The horizontal run around `op`, stopping before `other` and `other_b`.
    /// `None` for a flat 'polygon'.
    fn horizontal_run(&self, op: Ptr, stop_back: Ptr, stop_fwd: Ptr) -> Option<[Ptr; 2]> {
        let pts = &self.out_pts;
        let (mut a, mut b) = (op, op);
        loop {
            let prev = pts[a].prev;
            if pts[prev].pt.y() != pts[a].pt.y() || prev == b || prev == stop_back {
                break;
            }
            a = prev;
        }
        loop {
            let next = pts[b].next;
            if pts[next].pt.y() != pts[b].pt.y() || next == a || next == stop_fwd {
                break;
            }
            b = next;
        }
        (pts[b].next != a && pts[b].next != stop_fwd).then_some([a, b])
    }

    /// The first distinct neighbour of `op` on the line to `off_pt`, and whether it lies
    /// behind `op` in ring order.
    fn sloped_neighbour(&self, op: Ptr, off_pt: &P) -> Option<(Ptr, bool)> {
        let pts = &self.out_pts;
        let at = pts[op].pt;
        let misses =
            |opb: Ptr| pts[opb].pt.y() > at.y() || !slopes_equal_points(&at, &pts[opb].pt, off_pt);
        let mut opb = pts[op].next;
        while pts[opb].pt == at && opb != op {
            opb = pts[opb].next;
        }
        if !misses(opb) {
            return Some((opb, false));
        }
        opb = pts[op].prev;
        while pts[opb].pt == at && opb != op {
            opb = pts[opb].prev;
        }
        (!misses(opb)).then_some((opb, true))
    }

    /// There are 3 kinds of joins for output polygons:
    /// 1. Horizontal joins where out_pt1 & out_pt2 are vertices anywhere along (horizontal)
    ///    collinear edges (& off_pt is on the same horizontal).
    /// 2. Non-horizontal joins where out_pt1 & out_pt2 are at the same location at the
    ///    Bottom of the overlapping segment (& off_pt is above).
    /// 3. StrictSimple joins where edges touch but are not collinear and where
    ///    out_pt1, out_pt2 & off_pt all share the same point.
    fn join_points(&mut self, j: &mut Join<P>, out_rec1: Ptr, out_rec2: Ptr) -> bool {
        let (op1, op2) = (j.out_pt1, j.out_pt2);
        let (pt1, pt2) = (self.out_pts[op1].pt, self.out_pts[op2].pt);
        let is_horizontal = pt1.y() == j.off_pt.y();

        if is_horizontal && j.off_pt == pt1 && j.off_pt == pt2 {
            // Strictly Simple join.
            if out_rec1 != out_rec2 {
                return false;
            }
            let reversed = |op: Ptr| {
                let mut opb = self.out_pts[op].next;
                while opb != op && self.out_pts[opb].pt == j.off_pt {
                    opb = self.out_pts[opb].next;
                }
                self.out_pts[opb].pt.y() > j.off_pt.y()
            };
            let (reverse1, reverse2) = (reversed(op1), reversed(op2));
            if reverse1 == reverse2 {
                return false;
            }
            self.cross_link(j, op1, op2, reverse1)
        } else if is_horizontal {
            // Treat horizontal joins differently to non-horizontal joins since with
            // them we're not yet sure where the overlapping is. out_pt1.pt & out_pt2.pt
            // may be anywhere along the horizontal edge.
            let Some([op1, op1b]) = self.horizontal_run(op1, op2, op2) else {
                return false;
            };
            let Some([op2, op2b]) = self.horizontal_run(op2, op1b, op1) else {
                return false;
            };
            let x = |op: Ptr| self.out_pts[op].pt.x();
            // Op1 --> Op1b & Op2 --> Op2b are the extremites of the horizontal edges.
            let Some((left, right)) = get_overlap(x(op1), x(op1b), x(op2), x(op2b)) else {
                return false;
            };
            // When overlapping edges are joined, a spike will be created which needs to be
            // cleaned up. However, we don't want op1 or op2 caught up on the discard side
            // as either may still be needed for other joins.
            let within = |op: Ptr| x(op) >= left && x(op) <= right;
            let (at, discard_left_side) = if within(op1) {
                (op1, x(op1) > x(op1b))
            } else if within(op2) {
                (op2, x(op2) > x(op2b))
            } else if within(op1b) {
                (op1b, x(op1b) > x(op1))
            } else {
                (op2b, x(op2b) > x(op2))
            };
            let pt = self.out_pts[at].pt;
            j.out_pt1 = op1;
            j.out_pt2 = op2;
            self.join_horz(op1, op1b, op2, op2b, pt, discard_left_side)
        } else {
            // nb: For non-horizontal joins
            //    1. Jr.OutPt1.Pt.y() == Jr.OutPt2.Pt.y()
            //    2. Jr.OutPt1.Pt > Jr.OffPt.y()
            // Make sure the polygons are correctly oriented.
            let Some((op1b, reverse1)) = self.sloped_neighbour(op1, &j.off_pt) else {
                return false;
            };
            let Some((op2b, reverse2)) = self.sloped_neighbour(op2, &j.off_pt) else {
                return false;
            };
            if op1b == op1
                || op2b == op2
                || op1b == op2b
                || (out_rec1 == out_rec2 && reverse1 == reverse2)
            {
                return false;
            }
            self.cross_link(j, op1, op2, reverse1)
        }
    }

    /// The nearest `first_left` that still has points.
    fn parse_first_left(&self, mut first_left: Ptr) -> Ptr {
        while first_left != NULL && self.poly_outs[first_left].pts == NULL {
            first_left = self.poly_outs[first_left].first_left;
        }
        first_left
    }

    /// Tests if `new_out_rec` contains the polygon before reassigning first_left.
    fn fixup_first_lefts1(&mut self, old_out_rec: Ptr, new_out_rec: Ptr) {
        for i in 0..self.poly_outs.0.len() as Ptr {
            let OutRec {
                pts, first_left, ..
            } = self.poly_outs[i];
            if pts == NULL || first_left == NULL {
                continue;
            }
            if self.parse_first_left(first_left) == old_out_rec
                && poly2_contains_poly1(&self.out_pts, pts, self.poly_outs[new_out_rec].pts)
            {
                self.poly_outs[i].first_left = new_out_rec;
            }
        }
    }

    /// Reassigns first_left WITHOUT testing if `new_out_rec` contains the polygon.
    fn fixup_first_lefts2(&mut self, old_out_rec: Ptr, new_out_rec: Ptr) {
        for out_rec in &mut self.poly_outs.0 {
            if out_rec.first_left == old_out_rec {
                out_rec.first_left = new_out_rec;
            }
        }
    }

    fn update_out_pt_idxs(&mut self, outrec: Ptr) {
        let OutRec { idx, pts, .. } = self.poly_outs[outrec];
        let mut op = pts;
        loop {
            self.out_pts[op].idx = idx;
            op = self.out_pts[op].prev;
            if op == pts {
                break;
            }
        }
    }

    /// Settles hole states and owners after `out_rec1` was split into itself and `out_rec2`.
    /// Returns the ring whose orientation may have become wrong.
    fn relate_split_rings(&mut self, out_rec1: Ptr, out_rec2: Ptr) -> Option<Ptr> {
        let OutRec {
            is_hole,
            first_left,
            pts: pts1,
            ..
        } = self.poly_outs[out_rec1];
        let pts2 = self.poly_outs[out_rec2].pts;
        if poly2_contains_poly1(&self.out_pts, pts2, pts1) {
            // out_rec2 is contained by out_rec1.
            self.poly_outs[out_rec2].is_hole = !is_hole;
            self.poly_outs[out_rec2].first_left = out_rec1;
            if self.using_poly_tree {
                self.fixup_first_lefts2(out_rec2, out_rec1);
            }
            Some(out_rec2)
        } else if poly2_contains_poly1(&self.out_pts, pts1, pts2) {
            // out_rec1 is contained by out_rec2.
            self.poly_outs[out_rec2].is_hole = is_hole;
            self.poly_outs[out_rec1].is_hole = !is_hole;
            self.poly_outs[out_rec2].first_left = first_left;
            self.poly_outs[out_rec1].first_left = out_rec2;
            if self.using_poly_tree {
                self.fixup_first_lefts2(out_rec1, out_rec2);
            }
            Some(out_rec1)
        } else {
            // The 2 polygons are completely separate.
            self.poly_outs[out_rec2].is_hole = is_hole;
            self.poly_outs[out_rec2].first_left = first_left;
            if self.using_poly_tree {
                self.fixup_first_lefts1(out_rec1, out_rec2);
            }
            None
        }
    }

    fn join_common_edges(&mut self) {
        for i in 0..self.joins.len() {
            let mut join = self.joins[i];
            let out_rec1 = self.get_out_rec(self.out_pts[join.out_pt1].idx);
            let out_rec2 = self.get_out_rec(self.out_pts[join.out_pt2].idx);
            let (rec1, rec2) = (&self.poly_outs[out_rec1], &self.poly_outs[out_rec2]);
            if rec1.pts == NULL || rec2.pts == NULL || rec1.is_open || rec2.is_open {
                continue;
            }

            // Get the polygon fragment with the correct hole state (first_left)
            // before calling join_points().
            let hole_state_rec = if out_rec1 == out_rec2 {
                out_rec1
            } else {
                self.hole_state_rec(out_rec1, out_rec2)
            };
            if !self.join_points(&mut join, out_rec1, out_rec2) {
                continue;
            }

            if out_rec1 == out_rec2 {
                // Instead of joining two polygons, we've just created a new one by
                // splitting one polygon into two.
                self.poly_outs[out_rec1].pts = join.out_pt1;
                self.poly_outs[out_rec1].bottom_pt = NULL;
                let out_rec2 = self.create_out_rec();
                self.poly_outs[out_rec2].pts = join.out_pt2;
                self.update_out_pt_idxs(out_rec2);

                // We now need to check every OutRec.first_left pointer. If it points
                // to out_rec1 it may need to point to out_rec2 instead.
                if self.using_poly_tree {
                    for k in 0..out_rec2 {
                        let OutRec {
                            pts,
                            first_left,
                            is_hole,
                            ..
                        } = self.poly_outs[k];
                        if pts != NULL
                            && self.parse_first_left(first_left) == out_rec1
                            && is_hole != self.poly_outs[out_rec1].is_hole
                            && poly2_contains_poly1(&self.out_pts, pts, join.out_pt2)
                        {
                            self.poly_outs[k].first_left = out_rec2;
                        }
                    }
                }
                if let Some(inner) = self.relate_split_rings(out_rec1, out_rec2) {
                    self.fix_orientation(inner);
                }
            } else {
                // Joined 2 polygons together.
                let idx = self.poly_outs[out_rec1].idx;
                let rec2 = &mut self.poly_outs[out_rec2];
                rec2.pts = NULL;
                rec2.bottom_pt = NULL;
                rec2.idx = idx;
                self.poly_outs[out_rec1].is_hole = self.poly_outs[hole_state_rec].is_hole;
                if hole_state_rec == out_rec2 {
                    self.poly_outs[out_rec1].first_left = self.poly_outs[out_rec2].first_left;
                }
                self.poly_outs[out_rec2].first_left = out_rec1;
                if self.using_poly_tree {
                    self.fixup_first_lefts2(out_rec2, out_rec1);
                }
            }
        }
    }

    /// Splits every ring at its exactly duplicate, non-successive points.
    fn do_simple_polygons(&mut self) {
        let mut i = 0;
        while i < self.poly_outs.0.len() as Ptr {
            let outrec = i;
            i += 1;
            let mut op = self.poly_outs[outrec].pts;
            if op == NULL || self.poly_outs[outrec].is_open {
                continue;
            }
            // For each point in the polygon until a duplicate is found.
            loop {
                let mut op2 = self.out_pts[op].next;
                while op2 != self.poly_outs[outrec].pts {
                    if self.out_pts[op].pt == self.out_pts[op2].pt
                        && self.out_pts[op2].next != op
                        && self.out_pts[op2].prev != op
                    {
                        // Split the polygon into two.
                        let op3 = self.out_pts[op].prev;
                        let op4 = self.out_pts[op2].prev;
                        self.link(op4, op);
                        self.link(op3, op2);
                        self.poly_outs[outrec].pts = op;
                        let outrec2 = self.create_out_rec();
                        self.poly_outs[outrec2].pts = op2;
                        self.update_out_pt_idxs(outrec2);
                        self.relate_split_rings(outrec, outrec2);
                        op2 = op; // ie get ready for the next iteration
                    }
                    op2 = self.out_pts[op2].next;
                }
                op = self.out_pts[op].next;
                if op == self.poly_outs[outrec].pts {
                    break;
                }
            }
        }
    }
}

fn get_horz_direction<P: IntPoint>(horz_edge: &TEdge<P>) -> (Direction, i32, i32) {
    let (bot, top) = (horz_edge.bot.x(), horz_edge.top.x());
    if bot < top {
        (Direction::LeftToRight, bot, top)
    } else {
        (Direction::RightToLeft, top, bot)
    }
}

//------------------------------------------------------------------------------
// Miscellaneous public functions
//------------------------------------------------------------------------------

pub fn reverse_path<P>(p: &mut [P]) {
    p.reverse();
}

pub fn reverse_paths<P>(p: &mut [Path<P>]) {
    p.iter_mut().for_each(|path| path.reverse());
}

/// Splits self-intersecting paths into strictly simple ones.
pub fn simplify_polygons<'p, P, I>(in_polys: I, fill_type: PolyFillType) -> Paths<P>
where
    P: IntPoint + 'p,
    I: IntoIterator<Item = &'p [P]>,
{
    let mut c = Clipper::new();
    c.strictly_simple(true);
    c.add_paths(in_polys, PolyType::Subject, true);
    let mut out = Vec::new();
    c.execute(ClipType::Union, &mut out, fill_type, fill_type);
    out
}

pub fn simplify_polygon<P: IntPoint>(in_poly: &[P], fill_type: PolyFillType) -> Paths<P> {
    simplify_polygons([in_poly], fill_type)
}

fn distance_from_line_sqrd<P: IntPoint>(pt: &P, ln1: &P, ln2: &P) -> f64 {
    let a = f64::from(ln1.y().wrapping_sub(ln2.y()));
    let b = f64::from(ln2.x().wrapping_sub(ln1.x()));
    let at = |p: &P| a.mul_add(f64::from(p.x()), b * f64::from(p.y()));
    let c = at(pt) - at(ln1);
    c * c / a.mul_add(a, b * b)
}

/// Tests the distance of whichever point lies geometrically between the other two, which
/// makes it more likely to pick up 'spikes'.
fn slopes_near_collinear<P: IntPoint>(pt1: &P, pt2: &P, pt3: &P, dist_sqrd: f64) -> bool {
    let (a, b, c) = if pt1.x().wrapping_sub(pt2.x()).wrapping_abs()
        > pt1.y().wrapping_sub(pt2.y()).wrapping_abs()
    {
        (pt1.x(), pt2.x(), pt3.x())
    } else {
        (pt1.y(), pt2.y(), pt3.y())
    };
    let distance = if (a > b) == (a < c) {
        distance_from_line_sqrd(pt1, pt2, pt3)
    } else if (b > a) == (b < c) {
        distance_from_line_sqrd(pt2, pt1, pt3)
    } else {
        distance_from_line_sqrd(pt3, pt1, pt2)
    };
    distance < dist_sqrd
}

fn points_are_close<P: IntPoint>(pt1: &P, pt2: &P, dist_sqrd: f64) -> bool {
    let dx = f64::from(pt1.x().wrapping_sub(pt2.x()));
    let dy = f64::from(pt1.y().wrapping_sub(pt2.y()));
    dx.mul_add(dx, dy * dy) <= dist_sqrd
}

/// Default proximity of `CleanPolygon`, about sqrt(2).
pub const CLEAN_DISTANCE: f64 = 1.415;

/// Strips vertices closer than `distance` to a neighbour or to the line through both.
pub fn clean_polygon<P: IntPoint>(in_poly: &[P], distance: f64) -> Path<P> {
    let size = in_poly.len();
    if size == 0 {
        return Vec::new();
    }
    let mut out_pts = Arena(Vec::with_capacity(size));
    for (i, pt) in in_poly.iter().enumerate() {
        out_pts.0.push(OutPt {
            idx: 0,
            pt: *pt,
            next: ((i + 1) % size) as Ptr,
            prev: ((i + size - 1) % size) as Ptr,
        });
    }
    let exclude_op = |pts: &mut OutPts<P>, op: Ptr| {
        let OutPt { next, prev, .. } = pts[op];
        pts[prev].next = next;
        pts[next].prev = prev;
        pts[prev].idx = 0;
        prev
    };

    let mut size = size;
    let dist_sqrd = distance * distance;
    let mut op = 0;
    while out_pts[op].idx == 0 && out_pts[op].next != out_pts[op].prev {
        let OutPt { pt, next, prev, .. } = out_pts[op];
        let (next_pt, prev_pt) = (out_pts[next].pt, out_pts[prev].pt);
        if points_are_close(&pt, &prev_pt, dist_sqrd) {
            op = exclude_op(&mut out_pts, op);
            size -= 1;
        } else if points_are_close(&prev_pt, &next_pt, dist_sqrd) {
            exclude_op(&mut out_pts, next);
            op = exclude_op(&mut out_pts, op);
            size -= 2;
        } else if slopes_near_collinear(&prev_pt, &pt, &next_pt, dist_sqrd) {
            op = exclude_op(&mut out_pts, op);
            size -= 1;
        } else {
            out_pts[op].idx = 1;
            op = next;
        }
    }

    if size < 3 {
        size = 0;
    }
    let mut out_poly = Vec::with_capacity(size);
    for _ in 0..size {
        out_poly.push(out_pts[op].pt);
        op = out_pts[op].next;
    }
    out_poly
}

pub fn clean_polygons<P: IntPoint>(polys: &[Path<P>], distance: f64) -> Paths<P> {
    polys
        .iter()
        .map(|poly| clean_polygon(poly, distance))
        .collect()
}
