// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-21, of the regular slicing mode of Bambu Studio
//! v02.09.02.62, `src/libslic3r/TriangleMeshSlicer.cpp` up to `make_loops`,
//! and of `ClosestPointInRadiusLookup` in `Point.hpp` (Prusa Research, Bambu
//! Lab, Alessandro Ranellucci and contributors, AGPL-3.0).
//!
//! Studio cuts facets in parallel and appends their lines as threads finish,
//! so its line order, and with it the order and starts of the loops, varies
//! between runs. The port always takes the order of the facets, which is what
//! Studio does with one thread.
use super::{IndexedMesh, sort_by};
use crate::{PlaneSide, UNITS_PER_MM, Vec3};
use std::collections::HashMap;

/// Points in 1e-5 mm ticks. The last point connects to the first.
pub type Ring = Vec<[i64; 2]>;

/// What `make_loops` leaves of one plane. This is the boundary to
/// `make_expolygons`: nothing is merged, closed, simplified or dropped here.
/// The order of the loops, their first points and directions are Studio's.
/// Outer loops run counter-clockwise if the surface is wound outward.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub loops: Vec<Ring>,
    /// Chains whose ends found no partner within 2 mm. Studio drops them.
    pub open: Vec<Ring>,
}

const NONE: i32 = -1;

/// `IntersectionLine`. Each end lies on a mesh vertex or on a mesh edge. The
/// other id is -1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub a: [i64; 2],
    pub b: [i64; 2],
    pub a_id: i32,
    pub b_id: i32,
    pub edge_a_id: i32,
    pub edge_b_id: i32,
}

#[derive(Clone, Copy)]
struct Crossing {
    point: [i64; 2],
    point_id: i32,
    edge_id: i32,
}

impl Line {
    fn new(a: Crossing, b: Crossing) -> Self {
        Self {
            a: a.point,
            b: b.point,
            a_id: a.point_id,
            b_id: b.point_id,
            edge_a_id: a.edge_id,
            edge_b_id: b.edge_id,
        }
    }
}

fn at_vertex(v: Vec3, id: i32) -> Crossing {
    Crossing {
        point: [v[0] as i64, v[1] as i64],
        point_id: id,
        edge_id: NONE,
    }
}

fn on_edge(a: Vec3, b: Vec3, t: f64, edge_id: i32) -> Crossing {
    let between = |i: usize| {
        let (a, b) = (f64::from(a[i]), f64::from(b[i]));
        ((a - b).mul_add(t, b) + 0.5).floor() as i64
    };
    Crossing {
        point: [between(0), between(1)],
        point_id: NONE,
        edge_id,
    }
}

/// Where the plane divides the edge `b`-`a`.
fn position(z: f32, a: Vec3, b: Vec3) -> f64 {
    (f64::from(z) - f64::from(b[2])) / (f64::from(a[2]) - f64::from(b[2]))
}

/// `slice_facet` for a facet that is not horizontal. A facet owns its highest
/// vertex or edge, but not its lowest one.
fn slice_facet(
    z: f32,
    vertices: [Vec3; 3],
    ids: [i32; 3],
    edge_ids: [i32; 3],
    lowest: usize,
) -> Option<Line> {
    let mut points = [at_vertex([0.; 3], NONE); 3];
    let mut count = 0;
    let mut on_plane = None;
    for j in 0..3 {
        let k = (lowest + j) % 3;
        let l = (k + 1) % 3;
        let (mut a, mut b) = ((vertices[k], ids[k]), (vertices[l], ids[l]));
        let (above_a, above_b) = (a.0[2] > z, b.0[2] > z);
        if a.0[2] == z && b.0[2] == z {
            let third_below = vertices.iter().any(|v| v[2] < z);
            return third_below.then(|| Line::new(at_vertex(b.0, b.1), at_vertex(a.0, a.1)));
        }
        let mut add_vertex = |(v, id): (Vec3, i32), count: &mut usize| {
            if on_plane != Some(id) {
                on_plane = Some(id);
                points[*count] = at_vertex(v, id);
                *count += 1;
            }
        };
        if a.0[2] == z {
            add_vertex(a, &mut count);
        } else if b.0[2] == z {
            add_vertex(b, &mut count);
        } else if above_a != above_b {
            // Both facets of the edge interpolate it in the same direction.
            if a.1 > b.1 {
                std::mem::swap(&mut a, &mut b);
            }
            let t = position(z, a.0, b.0);
            if t <= 0. {
                add_vertex(a, &mut count);
            } else if t >= 1. {
                add_vertex(b, &mut count);
            } else {
                points[count] = on_edge(a.0, b.0, t, edge_ids[k]);
                count += 1;
            }
        }
    }
    (count == 2).then(|| Line::new(points[1], points[0]))
}

/// Our other tie policies, which Studio does not have, for planes that meet a
/// vertex. It counts as above or below the plane, so each cut facet has
/// exactly two cut edges and lines connect over edges alone. They may have no
/// length.
fn slice_facet_between(
    z: f32,
    vertices: [Vec3; 3],
    ids: [i32; 3],
    edge_ids: [i32; 3],
    above: [bool; 3],
) -> Option<Line> {
    let crossing = |rising: bool| {
        let k = (0..3).find(|&k| above[k] != rising && above[(k + 1) % 3] == rising)?;
        let l = (k + 1) % 3;
        let (a, b) = if ids[k] < ids[l] { (k, l) } else { (l, k) };
        let (a, b) = (vertices[a], vertices[b]);
        let t = position(z, a, b).clamp(0., 1.);
        Some(if a[2] == z || b[2] == z {
            let point = at_vertex(if a[2] == z { a } else { b }, NONE);
            Crossing {
                edge_id: edge_ids[k],
                ..point
            }
        } else {
            on_edge(a, b, t, edge_ids[k])
        })
    };
    Some(Line::new(crossing(false)?, crossing(true)?))
}

/// `slice_make_lines`: the lines of each plane in the order of the facets.
/// `vertices` are those of `mesh` in ticks and mm. The planes may come in any
/// order. Calls `hit` for each facet that leaves a line with some length.
pub fn cut_lines(
    mesh: &IndexedMesh,
    vertices: &[Vec3],
    edge_ids: &[[i32; 3]],
    planes: &[f32],
    side: PlaneSide,
    mut hit: impl FnMut(usize),
    cancelled: impl Fn() -> bool,
) -> Option<Vec<Vec<Line>>> {
    let mut order: Vec<usize> = (0..planes.len()).collect();
    order.sort_by(|&a, &b| planes[a].total_cmp(&planes[b]));
    let heights: Vec<f32> = order.iter().map(|&i| planes[i]).collect();
    let solid = (side == PlaneSide::Solid).then(|| upward_vertices(mesh, vertices));
    let mut tied = vec![false; planes.len()];
    if side != PlaneSide::Below {
        for v in vertices {
            let first = heights.partition_point(|&z| z < v[2]);
            let met = heights[first..].iter().take_while(|&&z| z == v[2]);
            order[first..]
                .iter()
                .zip(met)
                .for_each(|(&plane, _)| tied[plane] = true);
        }
    }
    let mut lines = vec![Vec::new(); planes.len()];
    for (facet, (triangle, &edges)) in mesh.triangles.iter().zip(edge_ids).enumerate() {
        if facet & 0xffff == 0 && cancelled() {
            return None;
        }
        let corners = triangle.map(|v| vertices[v as usize]);
        let ids = triangle.map(|v| v as i32);
        let zs = corners.map(|v| v[2]);
        let (min, max) = (zs[0].min(zs[1]).min(zs[2]), zs[0].max(zs[1]).max(zs[2]));
        if min == max {
            // The walls around a horizontal facet carry its outline.
            continue;
        }
        let lowest = if zs[1] == min {
            1
        } else if zs[2] == min {
            2
        } else {
            0
        };
        let first = heights.partition_point(|&z| z < min);
        for (&plane, &z) in order[first..].iter().zip(&heights[first..]) {
            if z > max {
                break;
            }
            let line = if !tied[plane] {
                slice_facet(z, corners, ids, edges, lowest)
            } else {
                let above = triangle.map(|v| {
                    let height = vertices[v as usize][2];
                    height > z || height == z && solid.as_ref().is_some_and(|s| s[v as usize])
                });
                slice_facet_between(z, corners, ids, edges, above)
            };
            if let Some(line) = line {
                if line.a != line.b {
                    hit(facet);
                }
                lines[plane].push(line);
            }
        }
    }
    Some(lines)
}

/// Vertices of horizontal facets that face up.
fn upward_vertices(mesh: &IndexedMesh, vertices: &[Vec3]) -> Vec<bool> {
    let mut upward = vec![false; vertices.len()];
    for t in &mesh.triangles {
        let [a, b, c] = t.map(|v| vertices[v as usize]);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if a[2] == b[2] && b[2] == c[2] && area > 0. {
            for &v in t {
                upward[v as usize] = true;
            }
        }
    }
    upward
}

/// `IntersectionReference`
#[derive(Clone, Copy, PartialEq, Eq)]
struct Reference {
    point_id: i32,
    edge_id: i32,
}

struct OpenPolyline {
    start: Reference,
    end: Reference,
    points: Ring,
    length: f64,
    consumed: bool,
}

/// `make_loops`
pub fn make_loops(lines: &[Line]) -> Section {
    let (mut loops, mut open) = chain_lines_by_triangle_connectivity(lines);
    for try_connect_reversed in [false, true] {
        chain_open_polylines_exact(&mut open, &mut loops, try_connect_reversed);
    }
    for try_connect_reversed in [false, true] {
        chain_open_polylines_close_gaps(&mut open, &mut loops, 2., try_connect_reversed);
    }
    let open = open
        .into_iter()
        .filter(|o| !o.consumed)
        .map(|o| o.points)
        .collect();
    Section { loops, open }
}

/// Connects lines of equally oriented triangles.
fn chain_lines_by_triangle_connectivity(lines: &[Line]) -> (Vec<Ring>, Vec<OpenPolyline>) {
    let sorted = |key: fn(&Line) -> i32| {
        let mut by_key: Vec<(i32, u32)> = (0..)
            .zip(lines)
            .map(|(i, line)| (key(line), i))
            .filter(|&(k, _)| k != NONE)
            .collect();
        sort_by(&mut by_key, |a, b| a.0 < b.0);
        by_key
    };
    let by_edge = sorted(|l| l.edge_a_id);
    let by_vertex = sorted(|l| l.a_id);
    let mut used = vec![false; lines.len()];
    let next_unused = |by_key: &[(i32, u32)], key: i32, used: &[bool]| {
        if key == NONE {
            return None;
        }
        by_key[by_key.partition_point(|&(k, _)| k < key)..]
            .iter()
            .take_while(|&&(k, _)| k == key)
            .map(|&(_, i)| i as usize)
            .find(|&i| !used[i])
    };
    let (mut loops, mut open) = (Vec::new(), Vec::new());
    for (seed, first) in lines.iter().enumerate() {
        if used[seed] {
            continue;
        }
        used[seed] = true;
        let mut points = vec![first.a];
        let mut last = first;
        while let Some(next) = next_unused(&by_edge, last.edge_b_id, &used)
            .or_else(|| next_unused(&by_vertex, last.b_id, &used))
        {
            last = &lines[next];
            points.push(last.a);
            used[next] = true;
        }
        if first.edge_a_id != NONE && first.edge_a_id == last.edge_b_id
            || first.a_id != NONE && first.a_id == last.b_id
        {
            loops.push(points);
        } else {
            points.push(last.b);
            open.push(OpenPolyline {
                start: Reference {
                    point_id: first.a_id,
                    edge_id: first.edge_a_id,
                },
                end: Reference {
                    point_id: last.b_id,
                    edge_id: last.edge_b_id,
                },
                length: length(&points),
                points,
                consumed: false,
            });
        }
    }
    (loops, open)
}

/// `open_polylines_sorted`: longest first.
fn sorted_by_length(open: &[OpenPolyline]) -> Vec<usize> {
    let mut out: Vec<usize> = (0..open.len()).filter(|&i| !open[i].consumed).collect();
    sort_by(&mut out, |&a, &b| open[a].length > open[b].length);
    out
}

/// One end of an open polyline: its index, and whether it is the start.
type End = (usize, bool);

fn reference((i, start): End, open: &[OpenPolyline]) -> Reference {
    if start { open[i].start } else { open[i].end }
}

/// Vertices are positive, edges negative. Vertex 0 and edge 0 collide, as
/// they do in Studio.
fn end_id(end: End, open: &[OpenPolyline]) -> i32 {
    let r = reference(end, open);
    if r.point_id >= 0 {
        r.point_id
    } else {
        -r.edge_id
    }
}

/// Connects open polylines over a common mesh edge or vertex, in the second
/// pass also against their direction. The first pass does not advance the
/// polyline's end reference after a join. That is Studio's behaviour.
fn chain_open_polylines_exact(
    open: &mut [OpenPolyline],
    loops: &mut Vec<Ring>,
    try_connect_reversed: bool,
) {
    let mut by_id: Vec<End> = Vec::with_capacity(2 * open.len());
    for i in 0..open.len() {
        for end in [(i, true), (i, false)] {
            let r = reference(end, open);
            if (end.1 || try_connect_reversed) && (r.point_id != NONE || r.edge_id != NONE) {
                by_id.push(end);
            }
        }
    }
    sort_by(&mut by_id, |&a, &b| end_id(a, open) < end_id(b, open));
    let equal_range = |by_id: &[End], id: i32, open: &[OpenPolyline]| {
        let first = by_id.partition_point(|&e| end_id(e, open) < id);
        let count = by_id[first..]
            .iter()
            .take_while(|&&e| end_id(e, open) == id)
            .count();
        first..first + count
    };
    for i in sorted_by_length(open) {
        if open[i].consumed {
            continue;
        }
        open[i].consumed = true;
        let end = (i, false);
        loop {
            let next = equal_range(&by_id, end_id(end, open), open)
                .map(|k| by_id[k])
                .find(|&(next, _)| !open[next].consumed);
            let Some(next) = next else {
                open[i].consumed = false;
                break;
            };
            let attached = std::mem::take(&mut open[next.0].points);
            let points = &mut open[i].points;
            if next.1 {
                points.extend(&attached[1..]);
            } else {
                points.extend(attached.iter().rev().skip(1));
            }
            open[i].length += std::mem::take(&mut open[next.0].length);
            open[next.0].consumed = true;
            if try_connect_reversed {
                let far = (next.0, !next.1);
                let find = |end: End| {
                    equal_range(&by_id, end_id(end, open), open).find(|&k| by_id[k] == end)
                };
                let (at, far_at) = (find(end), find(far));
                let far_reference = reference(far, open);
                let own = std::mem::replace(&mut open[i].end, far_reference);
                if far.1 {
                    open[far.0].start = own;
                } else {
                    open[far.0].end = own;
                }
                if let (Some(at), Some(far_at)) = (at, far_at) {
                    by_id.swap(at, far_at);
                }
            }
            let OpenPolyline {
                start, end: last, ..
            } = open[i];
            if start.edge_id != NONE && start.edge_id == last.edge_id
                || start.point_id != NONE && start.point_id == last.point_id
            {
                let mut points = std::mem::take(&mut open[i].points);
                points.pop();
                push_loop(points, loops, try_connect_reversed);
                break;
            }
        }
    }
}

/// Keeps a loop of three points or more. A loop patched together from both
/// orientations has none of its own and becomes counter-clockwise.
fn push_loop(mut points: Ring, loops: &mut Vec<Ring>, reorient: bool) {
    if points.len() >= 3 {
        if reorient && area(&points) < 0. {
            points.reverse();
        }
        loops.push(points);
    }
}

/// Connects open polylines whose ends are less than `max_gap` mm apart, in
/// the second pass also against their direction.
fn chain_open_polylines_close_gaps(
    open: &mut [OpenPolyline],
    loops: &mut Vec<Ring>,
    max_gap: f64,
    try_connect_reversed: bool,
) {
    let max_gap = (max_gap / 0.00001) as i32;
    for o in open.iter_mut().filter(|o| !o.consumed) {
        o.length = length(&o.points);
    }
    let sorted = sorted_by_length(open);
    let mut lookup = ClosestEnd::new(max_gap);
    for &i in &sorted {
        lookup.insert((i, true), open);
        if try_connect_reversed {
            lookup.insert((i, false), open);
        }
    }
    for i in sorted {
        if open[i].consumed {
            continue;
        }
        let end = (i, false);
        if try_connect_reversed {
            lookup.erase(end, open);
        }
        open[i].consumed = true;
        let mut joined = 1;
        loop {
            let next = lookup.find(end_point(end, open), open);
            let [first, last] = [(i, true), end].map(|e| end_point(e, open));
            let distance = distance2(last, first);
            let mut closed = distance < f64::from(max_gap) * f64::from(max_gap);
            if let Some((_, nearest)) = next
                && closed
                && distance < nearest
            {
                // Rather extend a short chain than close it across its gap.
                closed = distance.sqrt() < 0.3 * length(&open[i].points);
            }
            if closed {
                open[i].consumed = false;
                lookup.erase((i, true), open);
                let mut points = std::mem::take(&mut open[i].points);
                if distance == 0. {
                    points.pop();
                }
                push_loop(points, loops, try_connect_reversed && joined > 1);
                open[i].consumed = true;
                break;
            }
            let Some((next, _)) = next else {
                open[i].consumed = false;
                if try_connect_reversed {
                    lookup.insert(end, open);
                }
                break;
            };
            lookup.erase((next.0, true), open);
            if try_connect_reversed {
                lookup.erase((next.0, false), open);
            }
            let mut attached = std::mem::take(&mut open[next.0].points);
            open[next.0].consumed = true;
            if !next.1 {
                attached.reverse();
            }
            let skip = usize::from(attached[0] == last);
            open[i].points.extend(&attached[skip..]);
            joined += 1;
        }
    }
}

fn end_point((i, start): End, open: &[OpenPolyline]) -> [i64; 2] {
    let points = &open[i].points;
    if start {
        points[0]
    } else {
        points[points.len() - 1]
    }
}

/// `ClosestPointInRadiusLookup` over the ends of polylines not yet consumed.
/// Ends in one cell keep insertion order, and the first of equal distances
/// wins.
struct ClosestEnd {
    cells: HashMap<[i64; 2], Vec<End>>,
    radius: i32,
    grid_log2: u32,
}

impl ClosestEnd {
    fn new(radius: i32) -> Self {
        let mut resolution = 2 * radius + 4;
        let mut grid_log2 = 0;
        for (limit, bits) in [(32767, 16), (127, 8), (7, 4), (1, 2)] {
            if resolution > limit {
                resolution >>= bits;
                grid_log2 += bits;
            }
        }
        Self {
            cells: HashMap::new(),
            radius,
            grid_log2: grid_log2 + u32::from(resolution > 0),
        }
    }

    fn cell(&self, point: [i64; 2]) -> [i64; 2] {
        point.map(|v| v >> self.grid_log2)
    }

    fn insert(&mut self, end: End, open: &[OpenPolyline]) {
        if !open[end.0].consumed {
            self.cells
                .entry(self.cell(end_point(end, open)))
                .or_default()
                .push(end);
        }
    }

    fn erase(&mut self, end: End, open: &[OpenPolyline]) {
        if !open[end.0].consumed
            && let Some(cell) = self.cells.get_mut(&self.cell(end_point(end, open)))
            && let Some(at) = cell.iter().position(|&e| e == end)
        {
            cell.remove(at);
        }
    }

    fn find(&self, point: [i64; 2], open: &[OpenPolyline]) -> Option<(End, f64)> {
        let half = 1_i64 << self.grid_log2 >> 1;
        let corner = self.cell(point.map(|v| v + half));
        let mut best = None;
        let mut nearest = f64::MAX;
        for dy in [-1, 0] {
            for dx in [-1, 0] {
                for &end in self
                    .cells
                    .get(&[corner[0] + dx, corner[1] + dy])
                    .into_iter()
                    .flatten()
                {
                    if open[end.0].consumed {
                        continue;
                    }
                    let distance = distance2(point, end_point(end, open));
                    if distance < nearest {
                        (best, nearest) = (Some(end), distance);
                    }
                }
            }
        }
        let radius = f64::from(self.radius);
        best.filter(|_| nearest < radius * radius)
            .map(|end| (end, nearest))
    }
}

fn distance2(a: [i64; 2], b: [i64; 2]) -> f64 {
    let [x, y] = [a[0] - b[0], a[1] - b[1]].map(|v| v as f64);
    x * x + y * y
}

fn length(points: &[[i64; 2]]) -> f64 {
    let mut total = 0.;
    for w in points.windows(2) {
        total += distance2(w[1], w[0]).sqrt();
    }
    total
}

/// Twice the signed area.
fn area(points: &[[i64; 2]]) -> f64 {
    let mut area = 0_f64;
    let mut q = points[points.len() - 1];
    for &p in points {
        area = ((p[0] + q[0]) as f64).mul_add((p[1] - q[1]) as f64, area);
        q = p;
    }
    area
}

const _: () = assert!(UNITS_PER_MM.get() == 100_000);
