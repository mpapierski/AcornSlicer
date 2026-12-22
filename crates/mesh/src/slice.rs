//! Planar slicing: cuts meshes into horizontal layers of contours.
//!
//! Each layer is cut at its mid height. The mesh import, its repair and the
//! chaining of the cuts into loops are ports of Bambu Studio, see `studio`.
//! This module projects those loops to millimetres and keeps the points that
//! the projection leaves out.
//!
//! Outer boundaries come out counter-clockwise seen from above (+Z) and holes
//! clockwise, provided the mesh is consistently wound with outward normals.

use crate::studio::{ObjectFrame, Ring, Section, cut_lines, make_loops};
use crate::{IndexedMesh, Mesh, ObjectId, Plate, UNITS_PER_MM, Vec3};
use std::sync::atomic::{AtomicBool, Ordering};

/// Settings that control how the plate is cut into layers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceSettings {
    /// Height of every layer after the first, mm.
    pub layer_height: f32,
    /// Height of the first layer, mm.
    pub first_layer_height: f32,
}

impl Default for SliceSettings {
    fn default() -> Self {
        Self {
            layer_height: 0.2,
            first_layer_height: 0.2,
        }
    }
}

impl SliceSettings {
    pub const MIN_LAYER_HEIGHT: f32 = 0.01;
    /// No more layers than this are generated: 2 m of print at 0.01 mm.
    pub const MAX_LAYERS: usize = 200_000;

    /// Layer spans covering `0..max_z`. The last layer may end above `max_z`.
    /// Empty for a non-finite or non-positive `max_z`; at most
    /// [`Self::MAX_LAYERS`] long.
    pub fn layers(&self, max_z: f32) -> Vec<LayerSpan> {
        let h = self.layer_height.max(Self::MIN_LAYER_HEIGHT) as f64;
        let first = self.first_layer_height.max(Self::MIN_LAYER_HEIGHT) as f64;
        let max_z = max_z as f64;
        if !max_z.is_finite() || max_z <= 1e-9 {
            return Vec::new();
        }
        // An upper bound on the layers after the first; the loop below
        // decides exactly where to stop.
        let more = ((max_z - first) / h).ceil() + 1.0;
        let more = more.clamp(0.0, (Self::MAX_LAYERS - 1) as f64) as usize;
        let mut spans = Vec::with_capacity(more + 1);
        spans.push(LayerSpan {
            bottom: 0.0,
            top: first as f32,
        });
        // Tops are computed from the index, not accumulated, so they do not drift.
        for i in 1..=more {
            let bottom = first + h * (i - 1) as f64;
            if bottom >= max_z - 1e-6 {
                break;
            }
            spans.push(LayerSpan {
                bottom: bottom as f32,
                top: (first + h * i as f64) as f32,
            });
        }
        spans
    }
}

/// The vertical extent of one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerSpan {
    pub bottom: f32,
    pub top: f32,
}

impl LayerSpan {
    pub fn height(&self) -> f32 {
        self.top - self.bottom
    }

    /// Height of the cutting plane: the middle of the layer.
    pub fn slice_z(&self) -> f32 {
        (self.bottom + self.top) * 0.5
    }
}

/// A polyline in the layer's plane, world XY in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct Contour {
    pub object: ObjectId,
    pub points: Vec<[f32; 2]>,
    /// False when the mesh is not watertight and the loop could not be closed.
    pub closed: bool,
}

impl Contour {
    /// Shoelace area: positive for counter-clockwise (outer) loops, negative
    /// for clockwise (hole) loops. Zero for open contours.
    pub fn signed_area(&self) -> f32 {
        if !self.closed {
            return 0.0;
        }
        signed_area(&self.points) as f32
    }

    pub fn is_hole(&self) -> bool {
        self.closed && self.signed_area() < 0.0
    }

    /// Number of straight segments, including the closing one.
    pub fn segment_count(&self) -> usize {
        match self.points.len() {
            0 | 1 => 0,
            n if self.closed => n,
            n => n - 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub index: usize,
    pub span: LayerSpan,
    pub contours: Vec<Contour>,
}

/// The whole plate cut into layers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlicedPlate {
    pub settings: SliceSettings,
    pub layers: Vec<Layer>,
    /// Contours that could not be closed (holes or bad edges in a mesh).
    pub open_contours: usize,
    /// The plate is taller than [`SliceSettings::MAX_LAYERS`] layers (or has
    /// no finite height); layers above that were not sliced.
    pub truncated: bool,
}

impl SlicedPlate {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn contour_count(&self) -> usize {
        self.layers.iter().map(|l| l.contours.len()).sum()
    }

    pub fn segment_count(&self) -> usize {
        self.layers
            .iter()
            .flat_map(|l| &l.contours)
            .map(Contour::segment_count)
            .sum()
    }
}

/// Slices every visible object on the plate. Layers above the tallest
/// object's last contour are dropped.
pub fn slice_plate(plate: &Plate, settings: &SliceSettings) -> SlicedPlate {
    slice_plate_with(plate, settings, &AtomicBool::new(false)).expect("never cancelled")
}

/// Like [`slice_plate`], but gives up and returns `None` soon after `cancel`
/// is set, so a background job whose result is no longer wanted stops early.
pub fn slice_plate_with(plate: &Plate, settings: &SliceSettings, cancel: &AtomicBool) -> Option<SlicedPlate> {
    let Some(bounds) = plate.visible_bounds() else {
        return Some(SlicedPlate {
            settings: *settings,
            ..Default::default()
        });
    };
    let max_z = bounds.max[2];
    let spans = settings.layers(max_z);
    let truncated = !max_z.is_finite() || spans.last().is_some_and(|s| s.top < max_z - 1e-6);
    let planes: Vec<f32> = spans.iter().map(LayerSpan::slice_z).collect();
    let mut layers: Vec<Layer> = spans
        .iter()
        .enumerate()
        .map(|(index, &span)| Layer {
            index,
            span,
            contours: Vec::new(),
        })
        .collect();
    let mut open_contours = 0;
    for object in plate.objects().iter().filter(|o| o.visible) {
        let surface = object.mesh.surface();
        let offset = object.offset.map(|mm| mm as f32);
        let sections = sections(&surface, offset[2], &planes, PlaneSide::Above, None, cancel)?;
        for (layer, section) in layers.iter_mut().zip(&sections.planes) {
            for p in native(section, &sections.frame, offset) {
                open_contours += usize::from(!p.closed);
                layer.contours.push(Contour {
                    object: object.id,
                    points: p.points,
                    closed: p.closed,
                });
            }
        }
    }
    while layers.last().is_some_and(|l| l.contours.is_empty()) {
        layers.pop();
    }
    Some(SlicedPlate {
        settings: *settings,
        layers,
        open_contours,
        truncated,
    })
}

/// A chained cut through a mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct Polyline {
    pub points: Vec<[f32; 2]>,
    pub closed: bool,
}

/// Cuts a triangle soup (three positions per triangle, counter-clockwise
/// around the outward normal) translated by `offset` at each height in
/// `planes`. Returns one list of polylines per plane, in the same order.
///
/// The soup is imported like an STL file: Studio's repair connects it, turns
/// facets that disagree with their neighbours and turns the whole mesh if its
/// volume is negative. Triangles with non-finite coordinates are ignored.
pub fn slice_mesh(positions: &[Vec3], offset: Vec3, planes: &[f32]) -> Vec<Vec<Polyline>> {
    slice_mesh_on(positions, offset, planes, PlaneSide::Above)
}

/// Which side of an exactly coplanar surface to sample. Non-coincident
/// intersections use identical coordinates under all policies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlaneSide {
    #[default]
    Above,
    /// Studio's rule: a facet owns its highest vertex or edge, not its lowest.
    Below,
    /// Keep upward-facing horizontal surfaces and downward-facing ones
    /// on the cutting plane. Other ties use Above.
    Solid,
}

/// Like `slice_mesh`, with explicit ownership of vertices on the plane.
pub fn slice_mesh_on(positions: &[Vec3], offset: Vec3, planes: &[f32], side: PlaneSide) -> Vec<Vec<Polyline>> {
    slice_mesh_checked(positions, offset, planes, side).0
}

/// Connectivity of the repaired surface used for sectioning, and how much
/// of it the planes meet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MeshAudit {
    /// Studio's number of parts.
    pub shells: usize,
    /// Edges that are not used equally often in both directions.
    pub unbalanced_edges: usize,
    pub unsliced_shells: usize,
    pub invalid_faces: usize,
}

/// Collect actual intersections while the repaired mesh is still available.
/// This also catches missing horizontal caps invisible in the sections.
pub fn slice_mesh_checked(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
) -> (Vec<Vec<Polyline>>, MeshAudit) {
    let surface = IndexedMesh::import(positions);
    let sections =
        sections(&surface, offset[2], planes, side, None, &AtomicBool::new(false)).expect("never cancelled");
    let layers = sections.planes.iter().map(|s| native(s, &sections.frame, offset)).collect();
    let invalid_faces = invalid_faces(positions);
    (
        layers,
        MeshAudit {
            invalid_faces,
            ..sections.audit
        },
    )
}

fn invalid_faces(positions: &[Vec3]) -> usize {
    positions
        .chunks(3)
        .filter(|t| t.len() != 3 || !t.iter().flatten().all(|v| v.is_finite()))
        .count()
}

/// A point left out of a simplified polyline. Insert it before this index
/// (the length denotes the closing edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OmittedPoint {
    pub before: usize,
    pub point: [f32; 2],
}

/// Per-plane sections with the original intersections of each closed loop.
pub struct CheckedSections {
    /// Closed loops first, in Studio's order, then the chains left open. A
    /// loop starts at its first retained point and may be degenerate.
    pub layers: Vec<Vec<Polyline>>,
    pub omitted: Vec<Vec<Vec<OmittedPoint>>>,
    pub audit: MeshAudit,
}

/// Sections with the exact loops they were projected from.
pub struct GridSections {
    pub sections: CheckedSections,
    /// Studio's loops in ticks of the mesh's own XY, with kept and omitted
    /// points interleaved. Open chains have none.
    pub rings: Vec<Vec<Ring>>,
}

/// How the heights of a mesh reach the plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshHeight {
    /// Add the object's offset to every vertex.
    Direct,
    /// Studio's centring of the volume and drop onto the bed, each rounded
    /// to single precision.
    Centered,
}

/// Studio's loops of an object that stands `rise` mm above its own frame,
/// cut at plate heights. XY stays in the mesh's own coordinates.
pub fn slice_mesh_in_frame(
    mesh: &Mesh,
    rise: f32,
    planes: &[f32],
    side: PlaneSide,
    height: MeshHeight,
) -> GridSections {
    let lift = (height == MeshHeight::Centered).then(|| {
        // Zero for an object on the bed.
        mesh.bounds().map_or(0., |b| f64::from(rise) + f64::from(b.min[2]))
    });
    let sections = sections(&mesh.surface(), rise, planes, side, lift, &AtomicBool::new(false))
        .expect("never cancelled");
    let shift = sections.frame.shift();
    let mut out = GridSections {
        sections: CheckedSections {
            layers: Vec::with_capacity(planes.len()),
            omitted: Vec::with_capacity(planes.len()),
            audit: MeshAudit {
                invalid_faces: invalid_faces(&mesh.positions),
                ..sections.audit
            },
        },
        rings: Vec::with_capacity(planes.len()),
    };
    for Section { loops, open } in sections.planes {
        let (mut layer, mut omitted) = (Vec::new(), Vec::new());
        for ring in &loops {
            let (polyline, extra) = project(ring, true, shift, [0.; 3]);
            layer.push(polyline);
            omitted.push(extra);
        }
        for chain in &open {
            let (polyline, _) = project(chain, false, shift, [0.; 3]);
            layer.push(polyline);
            omitted.push(Vec::new());
        }
        out.sections.layers.push(layer);
        out.sections.omitted.push(omitted);
        let restore = |ring: Ring| ring.into_iter().map(|p| [p[0] + shift[0], p[1] + shift[1]]).collect();
        out.rings.push(loops.into_iter().map(restore).collect());
    }
    out
}

/// The loops of every plane before any polygon operation, in `frame`.
struct Sections {
    planes: Vec<Section>,
    frame: ObjectFrame,
    audit: MeshAudit,
}

/// `lift` selects Studio's vertex heights. Without it, `rise` is added.
fn sections(
    mesh: &IndexedMesh,
    rise: f32,
    planes: &[f32],
    side: PlaneSide,
    lift: Option<f64>,
    cancel: &AtomicBool,
) -> Option<Sections> {
    let bounds = crate::Aabb::from_points(mesh.vertices.iter().copied()).unwrap_or(crate::Aabb::new([0.; 3], [0.; 3]));
    let frame = ObjectFrame::new(bounds);
    let vertices = match lift {
        Some(lift) => frame.transform(mesh, lift),
        None => frame.transform_xy(mesh, rise),
    };
    let cancelled = || cancel.load(Ordering::Relaxed);
    if cancelled() {
        return None;
    }
    let (stats, parts) = mesh.stats();
    let mut sampled = vec![false; stats.parts];
    let edges = mesh.face_edge_ids();
    let hit = |facet: usize| sampled[parts[facet] as usize] = true;
    let lines = cut_lines(mesh, &vertices, &edges, planes, side, hit, cancelled)?;
    let planes = lines
        .into_iter()
        .map(|lines| (!cancelled()).then(|| make_loops(&lines)))
        .collect::<Option<_>>()?;
    Some(Sections {
        planes,
        frame,
        audit: MeshAudit {
            shells: stats.parts,
            unbalanced_edges: stats.unbalanced_edges,
            unsliced_shells: sampled.iter().filter(|&&s| !s).count(),
            invalid_faces: 0,
        },
    })
}

/// Plate polylines without the loops that enclose nothing. A loop can touch
/// itself, so a signed area of zero is not enough to tell.
fn native(section: &Section, frame: &ObjectFrame, offset: Vec3) -> Vec<Polyline> {
    let project = |ring: &Ring, closed| project(ring, closed, frame.shift(), offset).0;
    let loops = section.loops.iter().map(|ring| project(ring, true)).filter(|p| p.points.len() >= 3);
    let open = section.open.iter().map(|chain| project(chain, false));
    loops.chain(open.filter(|p| p.points.len() >= 2)).collect()
}

/// Millimetres in the frame of `offset`, without the points that lie on the
/// line through their neighbours up to rounding.
fn project(ring: &[[i64; 2]], closed: bool, shift: [i64; 2], offset: Vec3) -> (Polyline, Vec<OmittedPoint>) {
    let mm = |p: [i64; 2]| -> [f32; 2] {
        std::array::from_fn(|i| {
            let ticks = (p[i] + shift[i]) as f64;
            (ticks / f64::from(UNITS_PER_MM.get()) + f64::from(offset[i])) as f32
        })
    };
    let mut points = Vec::new();
    let mut omitted = Vec::new();
    for (&p, keep) in ring.iter().zip(corners(ring, closed)) {
        if keep {
            points.push(mm(p));
        } else {
            omitted.push(OmittedPoint {
                before: points.len(),
                point: mm(p),
            });
        }
    }
    (Polyline { points, closed }, omitted)
}

/// Marks the points needed to follow the outline within the rounding of its
/// points to the grid (Douglas-Peucker). Marks one point if all are equal.
fn corners(points: &[[i64; 2]], closed: bool) -> Vec<bool> {
    let n = points.len();
    let mut keep = vec![false; n];
    let distance2 = |a: [i64; 2], b: [i64; 2]| {
        let [x, y] = [a[0] - b[0], a[1] - b[1]].map(|v| v as f64);
        x * x + y * y
    };
    let farthest = |from: usize| {
        let candidates = (0..n).filter(|&i| points[i] != points[from]);
        candidates.max_by(|&i, &j| {
            let distance = |i: usize| distance2(points[from], points[i]);
            // The first of several.
            distance(i).total_cmp(&distance(j)).then(j.cmp(&i))
        })
    };
    // Anchor on the ends of a chain, or on two points of a loop that are
    // certainly corners: its lowest in (x, y) order is on the hull.
    let Some(first) = (if closed { (0..n).min_by_key(|&i| (points[i], i)) } else { Some(0) }) else {
        return keep;
    };
    keep[first] = true;
    let Some(far) = farthest(first) else { return keep };
    if closed {
        keep[far] = true;
        let (a, b) = (first.min(far), first.max(far));
        thin(points, a, b, &mut keep);
        thin(points, b, a + n, &mut keep);
    } else {
        keep[n - 1] = true;
        thin(points, 0, n - 1, &mut keep);
    }
    keep
}

/// [`douglas_peucker`], then again without each point it kept: an edge
/// parallel to a chord is split at any of its points, not only at its ends.
fn thin(points: &[[i64; 2]], first: usize, last: usize, keep: &mut [bool]) {
    let n = points.len();
    douglas_peucker(points, first, last, keep);
    let mut before = first;
    let mut i = first;
    while let Some(next) = (i + 1..=last).find(|&k| k == last || keep[k % n]) {
        if i > before {
            if farthest_from_chord(points, before, next).is_none() {
                keep[i % n] = false;
            } else {
                before = i;
            }
        }
        i = next;
    }
}

/// Marks in `keep` the points strictly between `first` and `last` (indices
/// wrap around `points`) needed to stay within the tolerance.
fn douglas_peucker(points: &[[i64; 2]], first: usize, last: usize, keep: &mut [bool]) {
    let mut stack = vec![(first, last)];
    while let Some((a, c)) = stack.pop() {
        if let Some(i) = farthest_from_chord(points, a, c) {
            keep[i % points.len()] = true;
            stack.push((a, i));
            stack.push((i, c));
        }
    }
}

/// The point between `a` and `c` that is farthest from the segment between
/// them, unless all are within the tolerance.
fn farthest_from_chord(points: &[[i64; 2]], a: usize, c: usize) -> Option<usize> {
    const TOLERANCE: f64 = 1.5; // ticks
    let at = |i: usize| points[i % points.len()].map(|v| v as f64);
    let (pa, pc) = (at(a), at(c));
    let mut worst = None;
    let mut worst_distance = TOLERANCE;
    for i in a + 1..c {
        let d = segment_distance(at(i), pa, pc);
        if d > worst_distance {
            worst = Some(i);
            worst_distance = d;
        }
    }
    worst
}

/// Distance from `p` to the segment `a`–`b`.
fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (ux, uy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = ux * ux + uy * uy;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (dx, dy) = (p[0] - (a[0] + ux * t), p[1] - (a[1] + uy * t));
    (dx * dx + dy * dy).sqrt()
}

fn signed_area<T: Copy + Into<f64>>(points: &[[T; 2]]) -> f64 {
    let n = points.len();
    let mut twice = 0.0f64;
    for i in 0..n {
        let [x0, y0] = points[i].map(Into::into);
        let [x1, y1] = points[(i + 1) % n].map(Into::into);
        twice += x0 * y1 - x1 * y0;
    }
    twice * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mesh;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    /// A closed ring (thick-walled tube) with `n` sides, centred on the origin.
    fn tube(outer: f32, inner: f32, height: f32, n: usize) -> Mesh {
        let mut m = Mesh::new();
        let ring = |r: f32, i: usize, z: f32| {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            [r * a.cos(), r * a.sin(), z]
        };
        for i in 0..n {
            let j = (i + 1) % n;
            // Outer wall faces out.
            m.push_triangle(ring(outer, i, 0.0), ring(outer, j, 0.0), ring(outer, j, height));
            m.push_triangle(ring(outer, i, 0.0), ring(outer, j, height), ring(outer, i, height));
            // Inner wall faces the axis.
            m.push_triangle(ring(inner, j, 0.0), ring(inner, i, 0.0), ring(inner, i, height));
            m.push_triangle(ring(inner, j, 0.0), ring(inner, i, height), ring(inner, j, height));
            // Top faces up, bottom faces down.
            m.push_triangle(ring(inner, i, height), ring(outer, i, height), ring(outer, j, height));
            m.push_triangle(ring(inner, i, height), ring(outer, j, height), ring(inner, j, height));
            m.push_triangle(ring(inner, i, 0.0), ring(outer, j, 0.0), ring(outer, i, 0.0));
            m.push_triangle(ring(inner, i, 0.0), ring(inner, j, 0.0), ring(outer, j, 0.0));
        }
        m
    }

    /// An `n`-sided prism of radius `r` whose side walls are split at every
    /// height in `rings` (sorted, first 0), capped top and bottom.
    fn ringed_cylinder(r: f32, rings: &[f32], n: usize) -> Mesh {
        let mut m = Mesh::new();
        let p = |i: usize, z: f32| {
            let a = std::f32::consts::TAU * (i % n) as f32 / n as f32;
            [r * a.cos(), r * a.sin(), z]
        };
        for w in rings.windows(2) {
            let (z0, z1) = (w[0], w[1]);
            for i in 0..n {
                m.push_triangle(p(i, z0), p(i + 1, z0), p(i + 1, z1));
                m.push_triangle(p(i, z0), p(i + 1, z1), p(i, z1));
            }
        }
        let (bottom, top) = (rings[0], *rings.last().unwrap());
        for i in 0..n {
            m.push_triangle([0.0, 0.0, top], p(i, top), p(i + 1, top));
            m.push_triangle([0.0, 0.0, bottom], p(i + 1, bottom), p(i, bottom));
        }
        m
    }

    #[test]
    fn cuts_next_to_vertex_rings_keep_every_corner() {
        // Cuts a hair away from a ring of vertices produce points within
        // microns of the corners; none of the polygon may be lost.
        let n = 512;
        let rings: Vec<f32> = (0..=12).map(|i| i as f32 * 10.0).collect();
        let m = ringed_cylinder(60.0, &rings, n);
        let ring = 50.0f32;
        let planes = [
            ring + 1e-4,
            ring + 1e-7,
            f32::from_bits(ring.to_bits() + 1),
            f32::from_bits(ring.to_bits() - 1),
            ring - 1e-4,
            0.1,
            119.9,
        ];
        let expected = n as f64 / 2.0 * 3600.0 * (std::f64::consts::TAU / n as f64).sin();
        for (plane, cut) in planes.iter().zip(slice_mesh(&m.positions, [0.0; 3], &planes)) {
            assert_eq!(cut.len(), 1, "z={plane}: {} loops", cut.len());
            let p = &cut[0];
            assert!(p.closed, "z={plane}");
            assert_eq!(p.points.len(), n, "z={plane}");
            let area = signed_area(&p.points);
            assert!((area - expected).abs() < 0.05, "z={plane}: area {area} vs {expected}");
        }
    }

    #[test]
    fn objects_touching_along_an_edge_give_two_loops() {
        // Two cubes sharing the vertical edge at (10, 10) in one mesh.
        let mut m = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let other = Mesh::cuboid([10.0, 10.0, 0.0], [20.0, 20.0, 10.0]);
        m.positions.extend_from_slice(&other.positions);
        m.normals.extend_from_slice(&other.normals);
        for cut in slice_mesh(&m.positions, [0.0; 3], &[2.5, 5.0]) {
            assert_eq!(cut.len(), 2, "{cut:?}");
            for p in &cut {
                assert!(p.closed, "{p:?}");
                assert_eq!(p.points.len(), 4);
                assert!(approx(signed_area(&p.points) as f32, 100.0, 1e-3));
            }
        }
    }

    #[test]
    fn duplicate_and_flipped_triangles_still_close() {
        let cube = Mesh::cuboid([0.0; 3], [10.0; 3]);
        // A triangle stored twice.
        let mut dup = cube.clone();
        let t: Vec<Vec3> = dup.positions[8 * 3..9 * 3].to_vec();
        dup.push_triangle(t[0], t[1], t[2]);
        // A triangle wound the wrong way.
        let mut flipped = cube.clone();
        flipped.positions.swap(8 * 3, 8 * 3 + 1);
        // The whole mesh inside out.
        let mut inside_out = cube.clone();
        for tri in inside_out.positions.as_chunks_mut::<3>().0 {
            tri.swap(0, 1);
        }
        // A triangle full of NaN.
        let mut nan = cube.clone();
        nan.positions.extend([[f32::NAN; 3], [-f32::NAN; 3], [f32::NAN; 3]]);
        for (name, m) in [("dup", dup), ("flipped", flipped), ("inside out", inside_out), ("nan", nan)] {
            let cut = &slice_mesh(&m.positions, [0.0; 3], &[5.0])[0];
            assert_eq!(cut.len(), 1, "{name}: {cut:?}");
            assert!(cut[0].closed, "{name}: {cut:?}");
            assert_eq!(cut[0].points.len(), 4, "{name}: {cut:?}");
            assert!(approx(signed_area(&cut[0].points) as f32, 100.0, 1e-3), "{name}: {cut:?}");
        }
    }

    #[test]
    fn layer_count_is_bounded() {
        let s = SliceSettings::default();
        assert!(s.layers(f32::INFINITY).is_empty());
        assert!(s.layers(f32::NAN).is_empty());
        assert_eq!(s.layers(1e30).len(), SliceSettings::MAX_LAYERS);
        assert_eq!(s.layers(f32::MAX).len(), SliceSettings::MAX_LAYERS);

        // A plate taller than the limit is sliced up to the limit and flagged.
        let mut plate = Plate::new([100.0, 100.0]);
        plate.add("tower", Mesh::cuboid([0.0; 3], [5.0, 5.0, 50_000.0])).unwrap();
        let sliced = slice_plate(&plate, &s);
        assert!(sliced.truncated);
        assert_eq!(sliced.layers.len(), SliceSettings::MAX_LAYERS);
        plate.add("cube", Mesh::cuboid([0.0; 3], [5.0; 3])).unwrap();
        plate.set_visible(ObjectId(1), false);
        assert!(!slice_plate(&plate, &s).truncated);
    }

    #[test]
    fn cancelled_slicing_returns_none() {
        let mut plate = Plate::new([100.0, 100.0]);
        plate.add("cube", Mesh::cuboid([0.0; 3], [10.0; 3])).unwrap();
        let cancel = AtomicBool::new(true);
        assert!(slice_plate_with(&plate, &SliceSettings::default(), &cancel).is_none());
        cancel.store(false, Ordering::Relaxed);
        assert!(slice_plate_with(&plate, &SliceSettings::default(), &cancel).is_some());
    }

    /// Triangles of `meshes` in one soup, with triangle `flip` (if any) of
    /// the first mesh wound backwards, in an order shuffled by `seed`.
    fn soup(meshes: &[Mesh], flip: Option<usize>, seed: u64) -> Vec<Vec3> {
        let mut tris: Vec<[Vec3; 3]> = Vec::new();
        for (mi, m) in meshes.iter().enumerate() {
            for (ti, t) in m.positions.as_chunks::<3>().0.iter().enumerate() {
                let mut t = *t;
                if mi == 0 && Some(ti) == flip {
                    t.swap(0, 1);
                }
                tris.push(t);
            }
        }
        // Fisher-Yates with a small LCG, so failures are reproducible.
        let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        for i in (1..tris.len()).rev() {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            tris.swap(i, (state >> 33) as usize % (i + 1));
        }
        tris.into_iter().flatten().collect()
    }

    #[test]
    fn open_mesh_is_turned_by_its_volume() {
        // A slab with a column on it, both missing their bottom faces: open,
        // but wound correctly. TriangleMesh::from_stl measures the volume
        // from the first vertex. From the column's it is negative, and the
        // whole mesh turns.
        let mut slab = Mesh::cuboid([0.0; 3], [100.0, 100.0, 2.0]);
        let mut column = Mesh::cuboid([45.0, 45.0, 2.0], [55.0, 55.0, 102.0]);
        for m in [&mut slab, &mut column] {
            m.positions.drain(..6); // triangles 0 and 1: the bottom face
        }
        for (order, sign) in [([&column, &slab], -1.0), ([&slab, &column], 1.0)] {
            let positions: Vec<Vec3> = order.iter().flat_map(|m| m.positions.iter().copied()).collect();
            let cuts = slice_mesh(&positions, [0.0; 3], &[1.0, 50.0]);
            assert_eq!(areas(&cuts[0]), [sign * 10_000.0]);
            assert_eq!(areas(&cuts[1]), [sign * 100.0]);
        }
    }

    #[test]
    fn touching_shells_with_a_flipped_triangle_follow_the_facet_order() {
        // stl_check_facets_exact pairs the four facets on an edge as they
        // come, so the two cubes may become one part and one loop. If the
        // cubes then run in opposite directions, their areas cancel out.
        let unit = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let by_edge = Mesh::cuboid([10.0, 10.0, 0.0], [20.0, 20.0, 10.0]);
        let by_face = Mesh::cuboid([10.0, 0.0, 0.0], [20.0, 10.0, 10.0]);
        let edge: [&[f32]; 5] = [&[100.0; 2], &[-100.0, 100.0], &[100.0; 2], &[200.0], &[0.0]];
        let face: [&[f32]; 5] = [&[-100.0, 100.0], &[0.0], &[200.0], &[200.0], &[200.0]];
        for (other, expected) in [(&by_edge, edge), (&by_face, face)] {
            for (seed, expected) in expected.into_iter().enumerate() {
                // Side triangles are 4..12; flip a different one each time.
                let positions = soup(&[unit.clone(), other.clone()], Some(4 + seed % 8), seed as u64);
                let cut = &slice_mesh(&positions, [0.0; 3], &[5.0])[0];
                assert!(cut.iter().all(|p| p.closed), "seed {seed}: {cut:?}");
                assert_eq!(areas(cut), expected, "seed {seed}");
            }
        }
    }

    #[test]
    fn randomly_wound_tube_keeps_outer_and_hole() {
        let tube = tube(10.0, 6.0, 4.0, 48);
        let mut positions = Vec::new();
        let mut state = 7u64;
        for t in tube.positions.as_chunks::<3>().0 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let mut t = *t;
            if state >> 63 == 1 {
                t.swap(0, 1);
            }
            positions.extend(t);
        }
        for cut in slice_mesh(&positions, [0.0; 3], &[1.0, 2.5]) {
            let mut areas: Vec<f64> = cut.iter().map(|p| signed_area(&p.points)).collect();
            areas.sort_by(f64::total_cmp);
            assert_eq!(areas.len(), 2, "{cut:?}");
            let poly = |r: f64| 24.0 * r * r * (std::f64::consts::TAU / 48.0).sin();
            assert!((areas[0] + poly(6.0)).abs() < 1e-3, "hole {areas:?}");
            assert!((areas[1] - poly(10.0)).abs() < 1e-3, "outer {areas:?}");
        }
    }

    #[test]
    fn embedded_body_with_a_flipped_triangle() {
        // A small block sunk into a big one, as in embossed text: one wrongly
        // wound triangle turns the small block into a hole only if it is the
        // block's first (stl_fix_normal_directions starts there).
        let big = Mesh::cuboid([0.0; 3], [20.0, 20.0, 10.0]);
        let small = Mesh::cuboid([5.0, 5.0, 0.0], [10.0, 10.0, 10.0]);
        for seed in 0..40 {
            let positions = soup(&[small.clone(), big.clone()], Some(4 + seed as usize % 8), seed);
            let cut = &slice_mesh(&positions, [0.0; 3], &[5.0])[0];
            let mut areas: Vec<f32> = cut.iter().map(|p| signed_area(&p.points) as f32).collect();
            areas.sort_by(f32::total_cmp);
            let small = if [1, 34].contains(&seed) { -25.0 } else { 25.0 };
            assert!(
                areas.len() == 2 && approx(areas[0], small, 1e-3) && approx(areas[1], 400.0, 1e-3),
                "seed {seed}: {areas:?}"
            );
        }
    }

    #[test]
    fn inside_out_mesh_with_a_crack_is_still_turned_around() {
        let mut m = Mesh::cuboid([0.0; 3], [10.0; 3]);
        for tri in m.positions.as_chunks_mut::<3>().0 {
            tri.swap(0, 1);
        }
        m.positions.drain(2 * 3..3 * 3); // one top triangle missing
        let cut = &slice_mesh(&m.positions, [0.0; 3], &[5.0])[0];
        assert_eq!(cut.len(), 1);
        assert!(approx(signed_area(&cut[0].points) as f32, 100.0, 1e-3), "{cut:?}");
    }

    #[test]
    fn double_sided_patch_leaves_an_open_mesh_to_its_volume() {
        // The open slab-and-column mesh, its missing bottoms patched with
        // faces stored in both windings. The patches cancel out.
        let mut slab = Mesh::cuboid([0.0; 3], [100.0, 100.0, 2.0]);
        let mut column = Mesh::cuboid([45.0, 45.0, 2.0], [55.0, 55.0, 102.0]);
        let mut patches = Vec::new();
        for m in [&mut slab, &mut column] {
            for t in m.positions.drain(..6).collect::<Vec<_>>().as_chunks::<3>().0 {
                patches.extend([t[0], t[1], t[2], t[1], t[0], t[2]]);
            }
        }
        let positions: Vec<Vec3> = column.positions.iter().chain(&slab.positions).chain(&patches).copied().collect();
        let cuts = slice_mesh(&positions, [0.0; 3], &[1.0, 50.0]);
        assert_eq!(areas(&cuts[0]), [-10_000.0]);
        assert_eq!(areas(&cuts[1]), [-100.0]);
    }

    #[test]
    fn hole_keeps_its_direction_next_to_a_cracked_outer_wall() {
        let mut m = tube(10.0, 6.0, 4.0, 48);
        // Flip one inner-wall triangle (8 per side: outer 2, inner 2, ...),
        // then drop the first outer-wall triangle.
        m.positions.swap(162 * 3, 162 * 3 + 1);
        m.positions.drain(..3);
        let cut = &slice_mesh(&m.positions, [0.0; 3], &[2.0])[0];
        assert!(cut.iter().all(|p| p.closed), "{cut:?}");
        let poly = |r: f32| 24.0 * r * r * (std::f32::consts::TAU / 48.0).sin();
        // The crack is narrower than 2 mm. A straight line closes it.
        let [hole, outer] = areas(cut)[..] else { panic!("{cut:?}") };
        assert!(approx(hole, -poly(6.0), 1e-3) && approx(outer, poly(10.0), 1e-3), "{hole} {outer}");
    }

    /// A 100 x 100 x 2 plate with a 10 x 10 column standing on it up to
    /// z = 102, as one closed body. Triangles 0 and 1 are the plate's
    /// bottom, the last two the column's top.
    fn plate_with_column() -> Vec<[Vec3; 3]> {
        let o = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let i = [[45.0f32, 45.0], [55.0, 45.0], [55.0, 55.0], [45.0, 55.0]];
        let p = |q: [f32; 2], z: f32| [q[0], q[1], z];
        let mut t = vec![
            [p(o[0], 0.0), p(o[3], 0.0), p(o[2], 0.0)],
            [p(o[0], 0.0), p(o[2], 0.0), p(o[1], 0.0)],
        ];
        for k in 0..4 {
            let j = (k + 1) % 4;
            t.push([p(o[k], 0.0), p(o[j], 0.0), p(o[j], 2.0)]);
            t.push([p(o[k], 0.0), p(o[j], 2.0), p(o[k], 2.0)]);
            t.push([p(o[k], 2.0), p(o[j], 2.0), p(i[j], 2.0)]);
            t.push([p(o[k], 2.0), p(i[j], 2.0), p(i[k], 2.0)]);
            t.push([p(i[k], 2.0), p(i[j], 2.0), p(i[j], 102.0)]);
            t.push([p(i[k], 2.0), p(i[j], 102.0), p(i[k], 102.0)]);
        }
        t.push([p(i[0], 102.0), p(i[1], 102.0), p(i[2], 102.0)]);
        t.push([p(i[0], 102.0), p(i[2], 102.0), p(i[3], 102.0)]);
        t
    }

    fn areas(cut: &[Polyline]) -> Vec<f32> {
        let mut a: Vec<f32> = cut.iter().filter(|p| p.closed).map(|p| signed_area(&p.points) as f32).collect();
        a.sort_by(f32::total_cmp);
        a
    }

    #[test]
    fn flat_based_part_with_openings_keeps_its_direction() {
        // A big flat opening and a small one far away must not make a
        // correctly wound part look inside out.
        let base = plate_with_column();
        let last = base.len() - 1;
        let missing: Vec<[Vec3; 3]> = base.iter().enumerate().filter(|&(n, _)| n != 0 && n != last).map(|(_, t)| *t).collect();
        let mut flipped = base.clone();
        flipped[0].swap(1, 2);
        flipped[last].swap(1, 2);
        for (name, t) in [("two openings", missing), ("two flipped", flipped)] {
            let positions: Vec<Vec3> = t.iter().flatten().copied().collect();
            let cuts = slice_mesh(&positions, [0.0; 3], &[1.0, 50.0]);
            assert_eq!(areas(&cuts[0]), [10_000.0], "{name}");
            assert_eq!(areas(&cuts[1]), [100.0], "{name}");
        }
    }

    #[test]
    fn faces_wound_the_wrong_way_are_turned_back() {
        // Whole faces reversed, as some exporters do: two long faces of a
        // bar, then three of the four walls of a square hole.
        let mut bar = Mesh::cuboid([0.0; 3], [100.0, 10.0, 10.0]);
        for t in &mut bar.positions.as_chunks_mut::<3>().0[4..8] {
            t.swap(0, 1);
        }
        let cut = &slice_mesh(&bar.positions, [0.0; 3], &[5.0])[0];
        assert_eq!(areas(cut), [1000.0]);

        let outer = Mesh::cuboid([0.0; 3], [20.0, 20.0, 10.0]);
        let mut hole = Mesh::cuboid([5.0, 5.0, 0.0], [15.0, 15.0, 10.0]);
        // The hole's walls face inward; leave one of them that way.
        for (n, t) in hole.positions.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            if !(4..6).contains(&n) {
                t.swap(0, 1);
            }
        }
        let cut = &slice_mesh(&[outer.positions, hole.positions].concat(), [0.0; 3], &[5.0])[0];
        assert_eq!(areas(cut), [-100.0, 400.0]);
    }

    #[test]
    fn shells_wound_the_wrong_way() {
        let cube = |min: Vec3, max: Vec3, inside_out: bool| {
            let mut m = Mesh::cuboid(min, max);
            if inside_out {
                m.positions.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(0, 1));
            }
            m.positions
        };
        // Two cubes side by side, one inside out. Studio only looks at the
        // volume of the whole mesh.
        let pair = [cube([0.0; 3], [10.0; 3], false), cube([20.0, 0.0, 0.0], [30.0, 10.0, 10.0], true)].concat();
        assert_eq!(areas(&slice_mesh(&pair, [0.0; 3], &[5.0])[0]), [-100.0, 100.0]);
        // A hollow cube: the void's shell faces inward and must stay a hole,
        // also when the whole mesh is inside out.
        for inside_out in [false, true] {
            let hollow =
                [cube([0.0; 3], [20.0; 3], inside_out), cube([5.0; 3], [15.0; 3], !inside_out)].concat();
            assert_eq!(areas(&slice_mesh(&hollow, [0.0; 3], &[10.0])[0]), [-100.0, 400.0], "{inside_out}");
        }
    }

    #[test]
    fn double_sided_faces() {
        // A bar whose front face is stored in both windings. Depending on
        // the order, the loop runs back along the face or skips a corner.
        let bar = Mesh::cuboid([0.0; 3], [100.0, 10.0, 10.0]);
        let mut extra = bar.positions[12..18].to_vec();
        extra.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(0, 1));
        let doubled = Mesh {
            positions: [bar.positions.clone(), extra].concat(),
            ..Mesh::new()
        };
        for (seed, area) in [1000.0, 500.0, 500.0, 1000.0].into_iter().enumerate() {
            let cut = &slice_mesh(&soup(std::slice::from_ref(&doubled), None, seed as u64), [0.0; 3], &[5.0])[0];
            assert_eq!(areas(cut), [area], "seed {seed}");
        }
        // Two cubes sharing a face, each with its own copy of it (the same
        // triangles, wound the other way): one body or two.
        let a = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let mut b = Mesh::cuboid([10.0, 0.0, 0.0], [20.0, 10.0, 10.0]);
        b.positions[30..36].copy_from_slice(&a.positions[24..30]); // left face := a's right face
        b.positions[30..36].as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(0, 1));
        let expected: [&[f32]; 6] = [&[200.0], &[100.0; 2], &[200.0], &[200.0], &[200.0], &[-100.0, 100.0]];
        for (seed, expected) in expected.into_iter().enumerate() {
            let cut = &slice_mesh(&soup(&[a.clone(), b.clone()], None, seed as u64), [0.0; 3], &[5.0])[0];
            assert_eq!(areas(cut), expected, "seed {seed}: {cut:?}");
        }
    }

    /// A box with each face cut into `n` x `n` squares, two triangles each,
    /// facing out.
    fn grid_box(lo: Vec3, hi: Vec3, n: usize) -> Vec<[Vec3; 3]> {
        let mut t = Vec::new();
        let at = |a: f32, b: f32, k: usize| a + (b - a) * k as f32 / n as f32;
        // (fixed axis, the two others in an order that faces +axis)
        for (axis, u, v) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
            for (side, w) in [(lo[axis], false), (hi[axis], true)] {
                for i in 0..n {
                    for j in 0..n {
                        let p = |di: usize, dj: usize| {
                            let mut q = [0.0; 3];
                            q[axis] = side;
                            q[u] = at(lo[u], hi[u], i + di);
                            q[v] = at(lo[v], hi[v], j + dj);
                            q
                        };
                        let (a, b, c, d) = (p(0, 0), p(1, 0), p(1, 1), p(0, 1));
                        if w {
                            t.extend([[a, b, c], [a, c, d]]);
                        } else {
                            t.extend([[a, c, b], [a, d, c]]);
                        }
                    }
                }
            }
        }
        t
    }

    fn turned(t: &[[Vec3; 3]]) -> Vec<[Vec3; 3]> {
        t.iter().map(|&[a, b, c]| [a, c, b]).collect()
    }

    fn cut_areas(t: &[[Vec3; 3]], z: f32) -> Vec<f32> {
        let positions: Vec<Vec3> = t.iter().flatten().copied().collect();
        areas(&slice_mesh(&positions, [0.0; 3], &[z])[0])
    }

    #[test]
    fn wide_double_sided_regions() {
        // A bar whose finely cut front face is stored in both windings.
        let bar = grid_box([0.0; 3], [100.0, 10.0, 10.0], 4);
        let front: Vec<_> = bar.iter().filter(|t| t.iter().all(|p| p[1] == 0.0)).copied().collect();
        assert_eq!(front.len(), 32);
        for t in [[bar.clone(), turned(&front)].concat(), [turned(&front), bar.clone()].concat()] {
            assert_eq!(cut_areas(&t, 5.0), [1000.0]);
        }
        // A whole body stored twice, either way round, stays two bodies.
        for (copy, area) in [(bar.clone(), 1000.0), (turned(&bar), -1000.0)] {
            assert_eq!(cut_areas(&[bar.clone(), copy].concat(), 5.0), [area, 1000.0]);
        }
    }

    #[test]
    fn touching_bodies_one_inside_out() {
        // Each cube keeps its own copy of the face they share; the inside-out
        // one's copy then runs the same way as the other's.
        let a = grid_box([0.0; 3], [10.0; 3], 2);
        let b = grid_box([10.0, 0.0, 0.0], [20.0, 10.0, 10.0], 2);
        for (a, b) in [(turned(&a), b.clone()), (a.clone(), turned(&b))] {
            assert_eq!(cut_areas(&[a, b].concat(), 5.0), [-100.0, 100.0]);
        }
    }

    #[test]
    fn void_behind_a_seam() {
        // A hollow box whose outside was tessellated as two halves that meet
        // at z = 10 without sharing edges (the upper walls have more
        // vertices): neither half holds the void on its own. The nearby
        // repair collapses facets at the T-junctions of the seam.
        let walls = |z0: f32, z1: f32, cols: usize| {
            let c = [[0.0f32, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
            let mut t = Vec::new();
            for k in 0..4 {
                let (a, b) = (c[k], c[(k + 1) % 4]);
                for i in 0..cols {
                    let f = |i: usize| i as f32 / cols as f32;
                    let p = [a[0] + (b[0] - a[0]) * f(i), a[1] + (b[1] - a[1]) * f(i)];
                    let q = [a[0] + (b[0] - a[0]) * f(i + 1), a[1] + (b[1] - a[1]) * f(i + 1)];
                    t.push([[p[0], p[1], z0], [q[0], q[1], z0], [q[0], q[1], z1]]);
                    t.push([[p[0], p[1], z0], [q[0], q[1], z1], [p[0], p[1], z1]]);
                }
            }
            t
        };
        let shell = grid_box([0.0; 3], [20.0; 3], 1);
        let bottom: Vec<_> = shell.iter().filter(|t| t.iter().all(|p| p[2] == 0.0)).copied().collect();
        let top: Vec<_> = shell.iter().filter(|t| t.iter().all(|p| p[2] == 20.0)).copied().collect();
        let outside = [bottom, walls(0.0, 10.0, 1), top, walls(10.0, 20.0, 2)].concat();
        let void = turned(&grid_box([5.0; 3], [15.0; 3], 1));
        for inside_out in [false, true] {
            let t = [outside.clone(), void.clone()].concat();
            let t = if inside_out { turned(&t) } else { t };
            for (z, outer) in [(7.0, 260.0), (13.0, 200.0)] {
                assert_eq!(cut_areas(&t, z), [-100.0, outer], "{inside_out} {z}");
            }
        }
    }

    #[test]
    fn parts_of_both_windings_on_one_plate() {
        // An inside-out hollow box next to a bigger box that is fine: only
        // the volume of the whole mesh decides, so the hollow one stays.
        let hollow = [grid_box([0.0; 3], [20.0; 3], 1), turned(&grid_box([5.0; 3], [15.0; 3], 1))].concat();
        let big = grid_box([40.0, 0.0, 0.0], [100.0, 60.0, 20.0], 1);
        assert_eq!(cut_areas(&[turned(&hollow), big.clone()].concat(), 10.0), [-400.0, 100.0, 3600.0]);
        assert_eq!(cut_areas(&[hollow, turned(&big)].concat(), 10.0), [-400.0, 100.0, 3600.0]);
        // A block standing free in the void of a hollow box is a body if it
        // is wound like the box.
        let outer = [grid_box([0.0; 3], [30.0; 3], 1), turned(&grid_box([5.0; 3], [25.0; 3], 1))].concat();
        let block = grid_box([10.0; 3], [20.0; 3], 1);
        for (a, b) in [(false, false), (true, false), (false, true), (true, true)] {
            let outer = if a { turned(&outer) } else { outer.clone() };
            let block = if b { turned(&block) } else { block.clone() };
            let area = if a == b { 100.0 } else { -100.0 };
            assert_eq!(cut_areas(&[outer, block].concat(), 15.0), [-400.0, area, 900.0], "{a} {b}");
        }
    }

    /// Walls around the square `lo..hi` from `z0` to `z1`, each side cut
    /// into `cols` columns, facing out (or in, toward the axis).
    fn square_walls(lo: f32, hi: f32, z0: f32, z1: f32, cols: usize, out: bool) -> Vec<[Vec3; 3]> {
        let c = [[lo, lo], [hi, lo], [hi, hi], [lo, hi]];
        let mut t = Vec::new();
        for k in 0..4 {
            let (a, b) = (c[k], c[(k + 1) % 4]);
            for i in 0..cols {
                let f = |i: usize| i as f32 / cols as f32;
                let p = [a[0] + (b[0] - a[0]) * f(i), a[1] + (b[1] - a[1]) * f(i)];
                let q = [a[0] + (b[0] - a[0]) * f(i + 1), a[1] + (b[1] - a[1]) * f(i + 1)];
                t.push([[p[0], p[1], z0], [q[0], q[1], z0], [q[0], q[1], z1]]);
                t.push([[p[0], p[1], z0], [q[0], q[1], z1], [p[0], p[1], z1]]);
            }
        }
        if out { t } else { turned(&t) }
    }

    /// The flat ring between squares `lo..hi` and `hole_lo..hole_hi` at
    /// height `z`, facing up (or down).
    fn square_ring(lo: f32, hi: f32, hole_lo: f32, hole_hi: f32, z: f32, up: bool) -> Vec<[Vec3; 3]> {
        let o = [[lo, lo], [hi, lo], [hi, hi], [lo, hi]];
        let i = [[hole_lo, hole_lo], [hole_hi, hole_lo], [hole_hi, hole_hi], [hole_lo, hole_hi]];
        let p = |q: [f32; 2]| [q[0], q[1], z];
        let mut t = Vec::new();
        for k in 0..4 {
            let n = (k + 1) % 4;
            t.push([p(o[k]), p(o[n]), p(i[n])]);
            t.push([p(o[k]), p(i[n]), p(i[k])]);
        }
        if up { t } else { turned(&t) }
    }

    #[test]
    fn bore_stored_as_its_own_surface() {
        // A plate with a square bore whose wall is a shell of its own: its
        // rims have twice the vertices of the plate's (T-junctions), or it
        // is not welded to the plate at all. It is a hole if it is wound
        // like the plate.
        let plate = [
            square_walls(0.0, 40.0, 0.0, 10.0, 1, true),
            square_ring(0.0, 40.0, 15.0, 25.0, 10.0, true),
            square_ring(0.0, 40.0, 15.0, 25.0, 0.0, false),
        ]
        .concat();
        let bore = square_walls(15.0, 25.0, 0.0, 10.0, 2, false);
        for (a, b) in [(false, false), (true, false), (false, true), (true, true)] {
            let plate = if a { turned(&plate) } else { plate.clone() };
            let bore = if b { turned(&bore) } else { bore.clone() };
            let area = if a == b { -100.0 } else { 100.0 };
            assert_eq!(cut_areas(&[plate, bore].concat(), 5.0), [area, 1600.0], "{a} {b}");
        }
        let apart: Vec<[Vec3; 3]> = bore.iter().map(|t| t.map(|p| [20.0 + (p[0] - 20.0) * 1.00001, 20.0 + (p[1] - 20.0) * 1.00001, p[2]])).collect();
        for inside_out in [false, true] {
            let t = [plate.clone(), apart.clone()].concat();
            let t = if inside_out { turned(&t) } else { t };
            let a = cut_areas(&t, 5.0);
            assert!(a.len() == 2 && approx(a[0], -100.0, 0.01) && a[1] == 1600.0, "{inside_out} {a:?}");
        }
    }

    #[test]
    fn pocket_stored_as_its_own_surface() {
        // A block with a pocket in its top, the pocket's walls and floor a
        // shell of their own meeting the top at T-junctions.
        let block = [
            square_walls(0.0, 40.0, 0.0, 20.0, 1, true),
            square_ring(0.0, 40.0, 15.0, 25.0, 20.0, true),
            square_ring(0.0, 40.0, 0.0, 0.0, 0.0, false),
        ]
        .concat();
        let walls = square_walls(15.0, 25.0, 10.0, 20.0, 2, false);
        // The floor, facing up, fans out from the middle to the walls'
        // bottom vertices.
        let rim: Vec<Vec3> = [[15.0, 15.0], [20.0, 15.0], [25.0, 15.0], [25.0, 20.0], [25.0, 25.0], [20.0, 25.0], [15.0, 25.0], [15.0, 20.0]]
            .map(|[x, y]| [x, y, 10.0])
            .to_vec();
        let floor: Vec<[Vec3; 3]> = (0..8).map(|k| [[20.0, 20.0, 10.0], rim[k], rim[(k + 1) % 8]]).collect();
        let pocket = [walls, floor].concat();
        for (a, b) in [(false, false), (true, false), (false, true), (true, true)] {
            let block = if a { turned(&block) } else { block.clone() };
            let pocket = if b { turned(&pocket) } else { pocket.clone() };
            let t = [block, pocket].concat();
            let area = if a == b { -100.0 } else { 100.0 };
            assert_eq!(cut_areas(&t, 15.0), [area, 1600.0], "{a} {b}");
            assert_eq!(cut_areas(&t, 5.0), [1600.0], "{a} {b}");
        }
    }

    #[test]
    fn void_behind_a_missing_triangle() {
        // A hollow box with one triangle of its top missing over the void,
        // next to another box so that rays are cast.
        let outer = grid_box([0.0; 3], [30.0; 3], 2);
        let top = outer.iter().position(|t| t.iter().all(|p| p[2] == 30.0)).unwrap();
        let outer: Vec<_> = outer.iter().enumerate().filter(|&(i, _)| i != top).map(|(_, t)| *t).collect();
        let void = turned(&grid_box([10.0; 3], [20.0; 3], 1));
        let other = grid_box([50.0, 0.0, 0.0], [60.0, 10.0, 30.0], 1);
        for inside_out in [false, true] {
            let t = [outer.clone(), void.clone(), other.clone()].concat();
            let t = if inside_out { turned(&t) } else { t };
            assert_eq!(cut_areas(&t, 15.0), [-100.0, 100.0, 900.0], "{inside_out}");
        }
    }

    #[test]
    fn many_voids_and_a_far_speck() {
        // A block with a thousand voids, and a speck far away that stretches
        // the bounds: every void stays, in bounded time.
        let mut t = grid_box([0.0; 3], [100.0; 3], 1);
        for i in 0..10 {
            for j in 0..10 {
                for k in 0..10 {
                    let lo = [4.0 + 10.0 * i as f32, 4.0 + 10.0 * j as f32, 4.0 + 10.0 * k as f32];
                    t.extend(turned(&grid_box(lo, lo.map(|c| c + 2.0), 1)));
                }
            }
        }
        t.extend(grid_box([1e3, 1e3, 0.0], [1e3 + 0.01, 1e3 + 0.01, 0.01], 1));
        let start = std::time::Instant::now();
        let a = cut_areas(&t, 55.0);
        assert!(start.elapsed().as_secs_f32() < 10.0, "{:?}", start.elapsed());
        assert_eq!(a.len(), 101);
        assert!(a[..100].iter().all(|&x| approx(x, -4.0, 1e-3)) && a[100] == 10_000.0, "{a:?}");
    }

    #[test]
    fn faces_stored_three_times() {
        let cube = grid_box([0.0; 3], [10.0; 3], 1);
        assert_eq!(cut_areas(&[cube.clone(), cube.clone(), cube.clone()].concat(), 5.0), [100.0; 3]);
        let side: Vec<_> = cube.iter().filter(|t| t.iter().all(|p| p[0] == 0.0)).copied().collect();
        for extra in [[side.clone(), side.clone()].concat(), [side.clone(), turned(&side)].concat()] {
            let cut = slice_mesh(&[cube.clone(), extra].concat().concat(), [0.0; 3], &[5.0]);
            assert!(cut[0].iter().all(|p| p.closed), "{cut:?}");
            assert_eq!(areas(&cut[0]), [100.0]);
        }
    }

    #[test]
    fn double_sided_body_with_an_opening() {
        // A box without a lid, every face stored both ways round.
        let cup: Vec<_> = grid_box([0.0; 3], [10.0; 3], 1).into_iter().filter(|t| !t.iter().all(|p| p[2] == 10.0)).collect();
        for t in [[cup.clone(), turned(&cup)].concat(), [turned(&cup), cup.clone()].concat()] {
            assert_eq!(cut_areas(&t, 5.0), [-100.0, 100.0]);
        }
    }

    #[test]
    fn shared_face_next_to_a_double_sided_one() {
        // Two touching cubes each with their own copy of the face between
        // them, and the top of one stored both ways round.
        let a = grid_box([0.0; 3], [10.0; 3], 1);
        let b = grid_box([10.0, 0.0, 0.0], [20.0, 10.0, 10.0], 1);
        let lid: Vec<_> = a.iter().filter(|t| t.iter().all(|p| p[2] == 10.0)).copied().collect();
        let t = [a, b, turned(&lid)].concat();
        let cut = slice_mesh(&t.concat(), [0.0; 3], &[5.0, 9.9]);
        for layer in &cut {
            assert!(layer.iter().all(|p| p.closed), "{cut:?}");
            assert_eq!(areas(layer), [100.0, 100.0]);
        }
    }

    #[test]
    fn island_touching_its_cavity_at_a_corner() {
        // A block standing in the corner of a hollow box's void, both with a
        // triangle missing at the corner they share: one vertex in common
        // does not make them one part.
        let missing_at = |t: Vec<[Vec3; 3]>, corner: Vec3| {
            let k = t.iter().position(|t| t.contains(&corner) && t.iter().all(|p| p[2] == corner[2])).unwrap();
            t.into_iter().enumerate().filter(|&(i, _)| i != k).map(|(_, t)| t).collect::<Vec<_>>()
        };
        let outer = grid_box([0.0; 3], [30.0; 3], 1);
        let void = missing_at(turned(&grid_box([5.0; 3], [25.0; 3], 1)), [5.0; 3]);
        let block = missing_at(grid_box([5.0; 3], [15.0; 3], 1), [5.0; 3]);
        for (a, b) in [(false, false), (true, false), (false, true), (true, true)] {
            let hollow = [outer.clone(), void.clone()].concat();
            let hollow = if a { turned(&hollow) } else { hollow };
            let block = if b { turned(&block) } else { block.clone() };
            let area = if a == b { 100.0 } else { -100.0 };
            assert_eq!(cut_areas(&[hollow, block].concat(), 10.0), [-400.0, area, 900.0], "{a} {b}");
        }
    }

    #[test]
    fn void_among_voids_on_every_side() {
        // A void whose faces each lie against another void's (cut
        // differently, so they are not shared): rays from it start on those
        // faces.
        let mut t = grid_box([0.0; 3], [50.0; 3], 1);
        t.extend(turned(&grid_box([20.0; 3], [30.0; 3], 2)));
        for axis in 0..3 {
            for side in [10.0, 30.0] {
                let mut lo = [20.0; 3];
                lo[axis] = side;
                t.extend(turned(&grid_box(lo, lo.map(|c| c + 10.0), 1)));
            }
        }
        for inside_out in [false, true] {
            let t = if inside_out { turned(&t) } else { t.clone() };
            let cut = slice_mesh(&t.concat(), [0.0; 3], &[24.0]);
            assert!(cut[0].iter().all(|p| p.closed), "{cut:?}");
            // The outside less five voids.
            let sum: f32 = areas(&cut[0]).iter().sum();
            assert!(approx(sum, 2500.0 - 500.0, 1e-2), "{inside_out} {:?}", areas(&cut[0]));
        }
    }

    #[test]
    fn t_junctions_close() {
        // A cube whose +x face is cut finer than the faces around it, upright
        // and turned about z (so the extra vertices are rounded off the
        // edges they should lie on).
        let coarse = grid_box([0.0; 3], [10.0; 3], 1);
        let fine = grid_box([0.0; 3], [10.0; 3], 2);
        let on_x = |t: &[Vec3; 3]| t.iter().all(|p| p[0] == 10.0);
        let cube: Vec<_> = coarse.iter().filter(|t| !on_x(t)).chain(fine.iter().filter(|t| on_x(t))).copied().collect();
        // The nearby repair moves the odd vertices of the upright one onto
        // corners and loses two facets.
        for (degrees, expected) in [(0.0f32, [63.0, 75.0]), (30.0, [100.0; 2]), (47.3, [100.0; 2])] {
            let (s, c) = degrees.to_radians().sin_cos();
            let t: Vec<[Vec3; 3]> = cube.iter().map(|t| t.map(|p| [p[0] * c - p[1] * s + 3.7, p[0] * s + p[1] * c - 1.3, p[2]])).collect();
            let cut = slice_mesh(&t.concat(), [0.0; 3], &[3.0, 6.0]);
            for (layer, expected) in cut.iter().zip(expected) {
                assert!(layer.len() == 1 && layer[0].closed, "{degrees}: {layer:?}");
                assert!(approx(signed_area(&layer[0].points) as f32, expected, 1e-2), "{degrees}: {layer:?}");
            }
        }
    }

    #[test]
    fn layer_spans() {
        let s = SliceSettings::default();
        let spans = s.layers(10.0);
        assert_eq!(spans.len(), 50);
        assert_eq!(spans[0], LayerSpan { bottom: 0.0, top: 0.2 });
        assert!(approx(spans[49].top, 10.0, 1e-5));
        assert!(approx(spans[10].slice_z(), 2.1, 1e-5));

        let s = SliceSettings {
            layer_height: 0.2,
            first_layer_height: 0.3,
        };
        let spans = s.layers(1.0);
        let tops: Vec<f32> = spans.iter().map(|s| s.top).collect();
        assert_eq!(tops.len(), 5);
        assert!(approx(tops[0], 0.3, 1e-6) && approx(tops[1], 0.5, 1e-6) && approx(tops[4], 1.1, 1e-6));

        assert!(s.layers(0.0).is_empty());
        // Zero or negative heights are clamped instead of looping forever.
        let silly = SliceSettings {
            layer_height: 0.0,
            first_layer_height: -1.0,
        };
        assert_eq!(silly.layers(1.0).len(), 100);
    }

    #[test]
    fn coincident_surfaces_have_one_owner_without_shifting_the_plane() {
        let mesh = crate::Mesh::cuboid([0.; 3], [3., 4., 1.]);
        let planes = [1., 0.5, 0., 0.5, 1_f32.next_down(), 1_f32.next_up()];
        let a = slice_mesh(&mesh.positions, [0.; 3], &planes);
        let b = slice_mesh_on(&mesh.positions, [0.; 3], &planes, PlaneSide::Below);
        let c = slice_mesh_on(&mesh.positions, [0.; 3], &planes, PlaneSide::Solid);
        // The two policies may start the same loop at another corner.
        assert_eq!((c[0].len(), b[0].len()), (1, 1));
        assert!(c[0][0].points.iter().all(|p| b[0][0].points.contains(p)));
        assert_eq!(areas(&c[0]), areas(&b[0]));
        assert_eq!(c[2], a[2]);
        assert!(a[0].is_empty() && b[2].is_empty());
        assert_eq!(a[2].len(), 1);
        assert_eq!(b[0].len(), 1);
        assert!(b[0][0].closed && a[2][0].closed);
        for i in [1, 3, 4, 5] {
            assert_eq!(a[i], b[i]);
        }
    }

    #[test]
    fn coincident_top_and_bottom_on_different_islands_both_survive() {
        let mut mesh = crate::Mesh::cuboid([0.; 3], [5., 5., 1.]);
        mesh.positions
            .extend(crate::Mesh::cuboid([6., 0., 1.], [9., 3., 3.]).positions);
        let cuts = slice_mesh_on(&mesh.positions, [0.; 3], &[1., 0.999, 1.001], PlaneSide::Solid);
        assert_eq!(cuts[0].len(), 2);
        assert_eq!(cuts[1].len(), 1);
        assert_eq!(cuts[2].len(), 1);
        assert!(cuts.iter().flatten().all(|c| c.closed));
    }

    #[test]
    fn cube_slices_into_ccw_squares() {
        let cube = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let planes: Vec<f32> = SliceSettings::default().layers(10.0).iter().map(|s| s.slice_z()).collect();
        let cuts = slice_mesh(&cube.positions, [5.0, 6.0, 0.0], &planes);
        assert_eq!(cuts.len(), 50);
        for layer in &cuts {
            assert_eq!(layer.len(), 1);
            let p = &layer[0];
            assert!(p.closed);
            assert_eq!(p.points.len(), 4, "{:?}", p.points);
            assert!(approx(signed_area(&p.points) as f32, 100.0, 1e-3));
            for q in &p.points {
                assert!(approx(q[0], 5.0, 1e-4) || approx(q[0], 15.0, 1e-4));
                assert!(approx(q[1], 6.0, 1e-4) || approx(q[1], 16.0, 1e-4));
            }
        }
    }

    #[test]
    fn tube_has_outer_loop_and_hole() {
        let m = tube(10.0, 6.0, 4.0, 48);
        let cuts = slice_mesh(&m.positions, [0.0; 3], &[1.0, 2.5]);
        for layer in cuts {
            assert_eq!(layer.len(), 2);
            let mut areas: Vec<f64> = layer.iter().map(|p| signed_area(&p.points)).collect();
            areas.sort_by(f64::total_cmp);
            assert!(layer.iter().all(|p| p.closed && p.points.len() == 48));
            // Regular 48-gon area: n/2 r^2 sin(2pi/n).
            let poly = |r: f64| 24.0 * r * r * (std::f64::consts::TAU / 48.0).sin();
            assert!((areas[0] + poly(6.0)).abs() < 1e-3, "hole {areas:?}");
            assert!((areas[1] - poly(10.0)).abs() < 1e-3, "outer {areas:?}");
        }
    }

    #[test]
    fn plane_through_vertices_still_closes() {
        // Two stacked cubes: side faces have vertices exactly at z = 5.
        // Drop the touching faces so the result is one closed box.
        let top = Mesh::cuboid([0.0, 0.0, 5.0], [10.0; 3]);
        let mut merged = Mesh::new();
        let lower = Mesh::cuboid([0.0; 3], [10.0, 10.0, 5.0]);
        for (i, n) in lower.normals.iter().enumerate() {
            if n[2] < 0.5 {
                let t = &lower.positions[i * 3..i * 3 + 3];
                merged.push_triangle(t[0], t[1], t[2]);
            }
        }
        for (i, n) in top.normals.iter().enumerate() {
            if n[2] > -0.5 {
                let t = &top.positions[i * 3..i * 3 + 3];
                merged.push_triangle(t[0], t[1], t[2]);
            }
        }
        let cuts = slice_mesh(&merged.positions, [0.0; 3], &[5.0, 0.0, 10.0, 4.9999]);
        let at5 = &cuts[0];
        assert_eq!(at5.len(), 1, "{at5:?}");
        assert!(at5[0].closed);
        assert!(approx(signed_area(&at5[0].points) as f32, 100.0, 1e-3));
        // Exactly at the bottom face: the bottom vertices count as below,
        // so the side walls are cut at their lower edge.
        assert_eq!(cuts[1].len(), 1);
        // Exactly at the top: nothing is strictly above.
        assert!(cuts[2].is_empty());
        assert_eq!(cuts[3].len(), 1);
    }

    #[test]
    fn hole_in_mesh_gives_open_contour() {
        let mut cube = Mesh::cuboid([0.0; 3], [10.0; 3]);
        // Remove one triangle of the +x wall (triangles 8 and 9).
        cube.positions.drain(8 * 3..9 * 3);
        cube.normals.remove(8);
        let cuts = slice_mesh(&cube.positions, [0.0; 3], &[5.0]);
        assert_eq!(cuts[0].len(), 1);
        assert!(!cuts[0][0].closed);
        assert!(cuts[0][0].points.len() >= 2);
    }

    /// The mesh in its own frame, at heights as they are.
    fn framed(mesh: &Mesh, planes: &[f32]) -> GridSections {
        slice_mesh_in_frame(mesh, 0., planes, PlaneSide::Above, MeshHeight::Direct)
    }

    #[test]
    fn retaining_intersections_preserves_public_sections_and_audit() {
        let mesh = Mesh::cuboid([0.; 3], [3., 4., 1.]);
        let planes = [0.1, 0.9, 1.5];
        let (native, audit) =
            slice_mesh_checked(&mesh.positions, [0.; 3], &planes, PlaneSide::Above);
        let full = framed(&mesh, &planes).sections;
        assert_eq!(native, full.layers);
        assert_eq!(audit, full.audit);
        assert_eq!(full.omitted.len(), planes.len());
        assert!(full.omitted[2].is_empty());
        for (rings, omitted) in full.layers.iter().zip(full.omitted).take(2) {
            assert_eq!(rings.len(), 1);
            let points = &rings[0].points;
            assert_eq!(points.len(), 4);
            assert_eq!(omitted[0].len(), 4);
            for p in &omitted[0] {
                // Each original triangulation diagonal crosses one side.
                let a = points[(p.before + 3) % 4];
                let b = points[p.before % 4];
                assert!(p.point != a && p.point != b);
                assert!(
                    (0..2).all(|d| p.point[d] >= a[d].min(b[d]) && p.point[d] <= a[d].max(b[d]))
                );
            }
        }
    }

    #[test]
    fn scaled_edges_keep_native_sections_and_omitted_vertices_aligned() {
        let mut mesh = Mesh::cuboid([0.; 3], [3., 4., 1.]);
        for p in &mut mesh.positions {
            if p[2] == 1. {
                p[0] += 0.11001;
            }
        }
        let grid = framed(&mesh, &[0., 0.5, 1.]);
        assert!(grid.rings[2].is_empty());
        // The shifted endpoint scales to 11001. Halfway along this
        // edge, rounding only the interpolated float would give 5500.
        assert!(grid.rings[1][0].contains(&[5501, 0]));
        for (i, rings) in grid.rings.iter().enumerate() {
            for (j, ring) in rings.iter().enumerate() {
                let mut native = grid.sections.layers[i][j].points.clone();
                for (n, p) in grid.sections.omitted[i][j].iter().enumerate() {
                    native.insert(p.before + n, p.point);
                }
                assert_eq!(ring.len(), native.len());
                for (p, q) in native.iter().zip(ring) {
                    for d in 0..2 {
                        assert!((f64::from(p[d]) * 100_000. - q[d] as f64).abs() <= 1.);
                    }
                }
            }
        }
    }

    #[test]
    fn scaled_volume_translation_survives_centering_and_mirroring() {
        let exact = crate::Aabb::new([0., -12., 0.], [2., -8., 1.]);
        assert_eq!(ObjectFrame::new(exact).shift(), [99_999, -999_999]);
        for (min, max, expected) in [
            (100., 125.2, [-1_259_999, 1_260_001]),
            (-125.2, -100., [-1_260_001, 1_259_999]),
            // The centre of the translated float mesh crosses a grid line.
            (100.1, 125.2, [-1_255_000, 1_255_000]),
        ] {
            let mesh = Mesh::cuboid([min, -2., 0.], [max, 2., 1.]);
            let shift = ObjectFrame::new(mesh.bounds().unwrap()).shift();
            let result = framed(&mesh, &[0.5]);
            let xs = result.rings[0][0].iter().map(|p| p[0] - shift[0]);
            assert_eq!([xs.clone().min().unwrap(), xs.max().unwrap()], expected);
        }
    }

    #[test]
    fn local_grid_preserves_slanted_cuts_across_large_offsets() {
        let mut mesh = Mesh::cuboid([-2., -1., 0.], [2., 1., 1.]);
        for p in &mut mesh.positions {
            if p[2] == 1. {
                p[0] += 0.125;
            }
        }
        let planes = [0., 0.5, 1.];
        let base = framed(&mesh, &planes);
        // Beyond the range of Studio's 32-bit ticks.
        mesh.translate([32_768. + 0.375, -131_072. - 0.125, 0.]);
        let mut shifted = framed(&mesh, &planes);
        for p in shifted.rings.iter_mut().flatten().flatten() {
            *p = [p[0] - 3_276_837_500, p[1] + 13_107_212_500];
        }
        assert_eq!(shifted.rings, base.rings);
        assert_eq!(shifted.sections.audit, base.sections.audit);
    }

    #[test]
    fn simplify_keeps_corners_and_spikes() {
        let kept = |points: &[[i64; 2]], closed| {
            let keep = corners(points, closed);
            points.iter().zip(keep).filter(|(_, k)| *k).map(|(&p, _)| p).collect::<Vec<_>>()
        };
        // The start stays the first retained point of the loop.
        let square = [[500, 0], [1000, 0], [1000, 1000], [0, 1000], [0, 500], [0, 0]];
        assert_eq!(kept(&square, true), [[1000, 0], [1000, 1000], [0, 1000], [0, 0]]);
        // Open polyline: endpoints stay, middle collinear point goes.
        assert_eq!(kept(&[[0, 0], [100, 0], [200, 0]], false), [[0, 0], [200, 0]]);
        // A back-and-forth spike is not "collinear between neighbours".
        assert!(kept(&[[0, 0], [1000, 0], [500, 0], [500, 500]], true).contains(&[1000, 0]));
        // Rounding to the grid moves a point by at most one tick.
        assert_eq!(kept(&[[0, 0], [500, 1], [1000, 0], [500, 900]], true).len(), 3);
        assert_eq!(kept(&[[0, 0], [500, 3], [1000, 0], [500, 900]], true).len(), 4);
        assert_eq!(kept(&[[7, 7]; 3], true).len(), 1);
        assert!(kept(&[], true).is_empty());
    }

    #[test]
    fn plate_slicing_tags_objects_and_skips_hidden() {
        let mut plate = Plate::new([200.0, 200.0]);
        let a = plate.add("a", Mesh::cuboid([0.0; 3], [20.0, 20.0, 10.0])).unwrap();
        let b = plate.add("b", tube(10.0, 6.0, 4.0, 24)).unwrap();
        let sliced = slice_plate(&plate, &SliceSettings::default());
        assert_eq!(sliced.layers.len(), 50);
        assert_eq!(sliced.open_contours, 0);
        let l0 = &sliced.layers[0];
        assert_eq!(l0.contours.iter().filter(|c| c.object == a).count(), 1);
        assert_eq!(l0.contours.iter().filter(|c| c.object == b).count(), 2);
        assert_eq!(l0.contours.iter().filter(|c| c.is_hole()).count(), 1);
        // The tube ends at 4 mm, so upper layers only hold the cube.
        assert!(sliced.layers[30].contours.iter().all(|c| c.object == a));
        // Contours are in world coordinates.
        let wb = plate.get(a).unwrap().world_bounds();
        let c = &l0.contours.iter().find(|c| c.object == a).unwrap().points;
        assert!(c.iter().all(|p| p[0] >= wb.min[0] - 1e-3 && p[0] <= wb.max[0] + 1e-3));

        plate.set_visible(a, false);
        let sliced = slice_plate(&plate, &SliceSettings::default());
        assert_eq!(sliced.layers.len(), 20, "trailing layers trimmed to the tube height");
        assert!(sliced.layers.iter().flat_map(|l| &l.contours).all(|c| c.object == b));

        plate.set_visible(b, false);
        assert!(slice_plate(&plate, &SliceSettings::default()).is_empty());
    }

    /// Set SLICER_TEST_STL=/path/to/model.stl to slice a real model.
    #[test]
    fn real_model_from_env() {
        let Ok(path) = std::env::var("SLICER_TEST_STL") else { return };
        let mesh = crate::parse_stl(&std::fs::read(path).unwrap()).unwrap();
        let mut plate = Plate::default();
        plate.add("model", mesh).unwrap();
        let t = std::time::Instant::now();
        let sliced = slice_plate(&plate, &SliceSettings::default());
        eprintln!(
            "{} layers, {} contours, {} segments, {} open in {:?}",
            sliced.layers.len(),
            sliced.contour_count(),
            sliced.segment_count(),
            sliced.open_contours,
            t.elapsed()
        );
        assert!(!sliced.is_empty());
    }
}
