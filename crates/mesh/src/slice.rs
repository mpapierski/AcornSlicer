//! Planar slicing: cuts meshes into horizontal layers of contours.
//!
//! Each layer is cut at its mid height. Triangle soups are welded by exact
//! vertex position so that the two triangles sharing an edge produce the same
//! intersection point, which lets segments be chained into closed loops by
//! edge identity instead of by floating-point distance.
//!
//! Outer boundaries come out counter-clockwise seen from above (+Z) and holes
//! clockwise, provided the mesh is consistently wound with outward normals.

use crate::{ObjectId, Plate, Vec3};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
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
        let per_plane = slice_mesh_with(
            &object.mesh.positions,
            object.offset,
            &planes,
            PlaneSide::Above,
            None,
            None,
            cancel,
        )?;
        for (layer, polylines) in layers.iter_mut().zip(per_plane) {
            for p in polylines {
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
/// Triangles with non-finite coordinates are ignored. A closed mesh that is
/// inside out (negative volume) is cut as if its winding were reversed, so
/// outer loops still come out counter-clockwise.
pub fn slice_mesh(positions: &[Vec3], offset: Vec3, planes: &[f32]) -> Vec<Vec<Polyline>> {
    slice_mesh_on(positions, offset, planes, PlaneSide::Above)
}

/// Which side of an exactly coplanar surface to sample. Non-coincident
/// intersections use identical coordinates under all policies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlaneSide {
    #[default]
    Above,
    Below,
    /// Keep upward-facing horizontal surfaces and downward-facing ones
    /// on the cutting plane. Other ties use Above.
    Solid,
}

impl PlaneSide {
    fn inclusive_vertices(self, mesh: &Welded) -> Vec<bool> {
        let mut above = vec![self == Self::Below; mesh.vertices.len()];
        if self == Self::Solid {
            for tri in &mesh.triangles {
                let [a, b, c] = tri.map(|v| mesh.vertices[v as usize]);
                if a[2] == b[2]
                    && b[2] == c[2]
                    && (b[0] - a[0]) * (c[1] - a[1]) > (b[1] - a[1]) * (c[0] - a[0])
                {
                    // Use one decision per welded vertex across incident
                    // triangles, including the sides of each horizontal cap.
                    for &v in tri {
                        above[v as usize] = true;
                    }
                }
            }
        }
        above
    }
}

/// Like `slice_mesh`, with explicit ownership of vertices on the plane.
pub fn slice_mesh_on(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
) -> Vec<Vec<Polyline>> {
    slice_mesh_with(
        positions,
        offset,
        planes,
        side,
        None,
        None,
        &AtomicBool::new(false),
    )
    .expect("never cancelled")
}

/// Connectivity of the welded, oriented surface used for sectioning.
/// A balanced shared edge may have more than two incident triangles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MeshAudit {
    pub shells: usize,
    pub unbalanced_edges: usize,
    pub unsliced_shells: usize,
    pub invalid_faces: usize,
}

/// Collect actual intersections while the welded mesh is still available.
/// This also catches missing horizontal caps invisible in the sections.
pub fn slice_mesh_checked(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
) -> (Vec<Vec<Polyline>>, MeshAudit) {
    let mut audit = MeshAudit::default();
    let slices = slice_mesh_with(
        positions,
        offset,
        planes,
        side,
        Some(&mut audit),
        None,
        &AtomicBool::new(false),
    )
    .expect("never cancelled");
    (slices, audit)
}

/// A point omitted by the mesh contour simplifier. Insert it before this
/// index in the simplified polyline (the length denotes the closing edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OmittedPoint {
    pub before: usize,
    pub point: [f32; 2],
}

/// Per-plane sections with the original intersections of each closed loop.
/// The optional detail is separate so native contours remain unchanged.
pub struct CheckedSections {
    pub layers: Vec<Vec<Polyline>>,
    pub omitted: Vec<Vec<Vec<OmittedPoint>>>,
    pub audit: MeshAudit,
}

/// Like `slice_mesh_checked`, also retain the vertices skipped by the
/// one-nanometre simplification pass. Rounding a nearly straight edge on
/// a different grid can turn one of these points into a corner.
pub fn slice_mesh_with_detail(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
) -> CheckedSections {
    detailed_sections(positions, offset, planes, side, None)
}

/// Evaluate the same welded edges on an integer XY grid. Native polylines,
/// simplification and the mesh audit still use the original intersections.
/// The companion contains the grid coordinates of the kept and omitted
/// vertices, interleaved in the original loop order. Open chains have none.
pub struct GridSections {
    pub sections: CheckedSections,
    pub rings: Vec<Vec<Vec<[i64; 2]>>>,
}

pub fn slice_mesh_with_grid(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
    units_per_mm: std::num::NonZeroU32,
) -> GridSections {
    slice_mesh_with_grid_at(positions, offset, planes, side, units_per_mm, [0.; 2])
}

/// Scale grid endpoints relative to an XY origin in the section's frame.
/// The origin is restored on the integer lattice after interpolation.
/// Only the companion grid uses this frame. Native cuts, mesh validation
/// and plane selection have exactly the same inputs as `slice_mesh_with_detail`.
pub fn slice_mesh_with_grid_at(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
    units_per_mm: std::num::NonZeroU32,
    origin: [f32; 2],
) -> GridSections {
    slice_mesh_in_frame(positions, offset, planes, side, units_per_mm, origin, None)
}

/// Placement of a section's companion XY grid, independent of the plate.
#[derive(Clone, Copy, Debug)]
pub enum GridOrigin {
    /// Scale relative to a supplied point.
    Local([f32; 2]),
    /// Scale centred mesh vertices, then apply the volume transform.
    Centered(crate::Aabb),
}

impl From<[f32; 2]> for GridOrigin {
    fn from(origin: [f32; 2]) -> Self {
        Self::Local(origin)
    }
}

impl GridOrigin {
    /// Object-space origin added back after interpolating in the local grid.
    pub fn shift(self, units_per_mm: std::num::NonZeroU32) -> [i64; 2] {
        self.transform(units_per_mm).2
    }

    fn transform(self, units_per_mm: std::num::NonZeroU32) -> ([f64; 2], [f32; 2], [i64; 2]) {
        let scale = f64::from(units_per_mm.get());
        match self {
            Self::Local(origin) => {
                let origin = origin.map(f64::from);
                (origin, [0.; 2], origin.map(|x| (x * scale).round() as i64))
            }
            Self::Centered(bounds) => {
                // Studio v02.09.02.62, ModelVolume::center_geometry_after_creation.
                // The vertices move by a float vector, the volume by a double.
                let center: [f64; 2] = std::array::from_fn(|i| {
                    (f64::from(bounds.min[i]) + f64::from(bounds.max[i])) * 0.5
                });
                let origin = center.map(|v| v as f32);
                // PrintObject takes the integer part of the transformed
                // bounding box centre. The fractional translation belongs
                // in the scaled float transform, before interpolation.
                let shift = std::array::from_fn(|i| {
                    let lo = f64::from(bounds.min[i] - origin[i]);
                    let hi = f64::from(bounds.max[i] - origin[i]);
                    // Point::new_scale divides by the grid spacing before
                    // truncation. Multiplying can differ by one tick.
                    ((center[i] + (lo + hi) * 0.5) / scale.recip()) as i64
                });
                let translation =
                    std::array::from_fn(|i| (center[i] * scale - shift[i] as f64) as f32);
                (origin.map(f64::from), translation, shift)
            }
        }
    }
}

/// Cut an object with an optional single-precision Z transform. The
/// center is in the input mesh's frame. Plane heights stay in plate
/// coordinates. Unlike the XY grid origin, this affects *both* cuts.
pub fn slice_mesh_in_frame(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
    units_per_mm: std::num::NonZeroU32,
    origin: impl Into<GridOrigin>,
    z_center: Option<f32>,
) -> GridSections {
    let mut rings = vec![vec![]; planes.len()];
    let (origin, translation, shift) = origin.into().transform(units_per_mm);
    let grid = Grid {
        scale: units_per_mm.get() as f32,
        translation,
        origin,
        z_center,
        shift,
        rings: &mut rings,
    };
    let sections = detailed_sections(positions, offset, planes, side, Some(grid));
    GridSections { sections, rings }
}

struct Grid<'a> {
    scale: f32,
    translation: [f32; 2],
    origin: [f64; 2],
    z_center: Option<f32>,
    shift: [i64; 2],
    rings: &'a mut [Vec<Vec<[i64; 2]>>],
}
struct Details<'a> {
    omitted: &'a mut [Vec<Vec<OmittedPoint>>],
    grid: Option<Grid<'a>>,
}

fn detailed_sections(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
    grid: Option<Grid<'_>>,
) -> CheckedSections {
    let mut audit = MeshAudit::default();
    let mut omitted = vec![vec![]; planes.len()];
    let layers = slice_mesh_with(
        positions,
        offset,
        planes,
        side,
        Some(&mut audit),
        Some(Details {
            omitted: &mut omitted,
            grid,
        }),
        &AtomicBool::new(false),
    )
    .expect("never cancelled");
    CheckedSections {
        layers,
        omitted,
        audit,
    }
}

fn slice_mesh_with(
    positions: &[Vec3],
    offset: Vec3,
    planes: &[f32],
    side: PlaneSide,
    audit: Option<&mut MeshAudit>,
    mut detail: Option<Details<'_>>,
    cancel: &AtomicBool,
) -> Option<Vec<Vec<Polyline>>> {
    let z_center = detail.as_ref().and_then(|d| d.grid.as_ref()?.z_center);
    let mut local = offset;
    if z_center.is_some() {
        local[2] = 0.;
    }
    let mut welded = Welded::new(positions, local, cancel)?;
    if let Some(center) = z_center {
        // ModelVolume::center_geometry_after_creation and
        // transform_mesh_vertices_for_slicing each round once to float.
        // Preserve the original topology for welding and shell audits.
        let translation = center + offset[2];
        for vertex in &mut welded.vertices {
            vertex[2] = f64::from((vertex[2] as f32 - center) + translation);
        }
    }
    let mut result = vec![Vec::new(); planes.len()];
    let mut sampled = audit.as_ref().map(|_| vec![false; welded.triangles.len()]);

    let inclusive = side.inclusive_vertices(&welded);
    // Visit planes bottom-up, sweeping an active set of triangles.
    let mut plane_order: Vec<usize> = (0..planes.len()).collect();
    plane_order.sort_by(|&a, &b| planes[a].total_cmp(&planes[b]));
    let z_range: Vec<(f64, f64)> = welded
        .triangles
        .iter()
        .map(|t| {
            let zs = t.map(|v| welded.vertices[v as usize][2]);
            (zs[0].min(zs[1]).min(zs[2]), zs[0].max(zs[1]).max(zs[2]))
        })
        .collect();
    let mut by_min: Vec<usize> = (0..welded.triangles.len()).collect();
    by_min.sort_by(|&a, &b| z_range[a].0.total_cmp(&z_range[b].0));
    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    let mut next = 0;
    let mut active: Vec<usize> = Vec::new();
    let mut segments: Vec<(u64, u64)> = Vec::new();
    for &pi in &plane_order {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let z = planes[pi] as f64;
        while next < by_min.len() && z_range[by_min[next]].0 <= z {
            active.push(by_min[next]);
            next += 1;
        }
        // Both limits are candidates. The vertex policy resolves exact ties.
        active.retain(|&t| z_range[t].1 >= z);

        segments.clear();
        for &t in &active {
            if let Some(seg) = welded.cut(t, z, &inclusive) {
                if let Some(hits) = &mut sampled
                    && !hits[t]
                    && welded.edge_point(seg.0, z) != welded.edge_point(seg.1, z)
                {
                    hits[t] = true;
                }
                segments.push(seg);
            }
        }
        let mut keys = Vec::new();
        let grid = detail.as_ref().is_some_and(|d| d.grid.is_some());
        result[pi] = chain(
            &segments,
            |key| welded.edge_point(key, z),
            detail.as_mut().map(|d| &mut d.omitted[pi]),
            grid.then_some(&mut keys),
        );
        if let Some(grid) = detail.as_mut().and_then(|d| d.grid.as_mut()) {
            grid.rings[pi] = keys
                .into_iter()
                .map(|ring| {
                    ring.into_iter()
                        .map(|k| welded.grid_point(k, z, grid))
                        .collect()
                })
                .collect();
        }
    }
    if let (Some(audit), Some(sampled)) = (audit, sampled) {
        audit.invalid_faces = positions
            .chunks(3)
            .filter(|t| t.len() != 3 || !t.iter().flatten().all(|v| v.is_finite()))
            .count();
        let mut components = ParityUnion::new(welded.triangles.len());
        let mut edges = HashMap::with_capacity(welded.triangles.len() * 3 / 2);
        for (i, &[a, b, c]) in welded.triangles.iter().enumerate() {
            for (v, w) in [(a, b), (b, c), (c, a)] {
                let (first, balance) = edges.entry(edge_key(v, w)).or_insert((i, 0_i64));
                components.union(i, *first, false);
                *balance += if v < w { 1 } else { -1 };
            }
        }
        audit.unbalanced_edges = edges.values().filter(|(_, balance)| *balance != 0).count();
        let mut hits = vec![false; sampled.len()];
        for (i, hit) in sampled.into_iter().enumerate() {
            let root = components.find(i).0;
            hits[root] |= hit;
        }
        for (i, hit) in hits.into_iter().enumerate() {
            if components.find(i).0 == i {
                audit.shells += 1;
                audit.unsliced_shells += usize::from(!hit);
            }
        }
    }
    Some(result)
}

/// Triangle soup with duplicate vertices merged by exact position, and the
/// triangles wound so that they face outward.
struct Welded {
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
}

impl Welded {
    /// `None` if `cancel` was set while welding.
    fn new(positions: &[Vec3], offset: Vec3, cancel: &AtomicBool) -> Option<Self> {
        let (vertices, triangles) = Self::weld(positions, offset, cancel)?;
        let mut welded = Self { vertices, triangles };
        welded.orient(cancel)?;
        Some(welded)
    }

    /// Vertices and triangles.
    #[allow(clippy::type_complexity)]
    fn weld(positions: &[Vec3], offset: Vec3, cancel: &AtomicBool) -> Option<(Vec<[f64; 3]>, Vec<[u32; 3]>)> {
        let mut index: HashMap<[u32; 3], u32> = HashMap::with_capacity(positions.len() / 2);
        let mut vertices = Vec::new();
        let mut triangles = Vec::with_capacity(positions.len() / 3);
        // Each face once, keyed by its vertices in increasing order, so a
        // copy wound either way finds it.
        let mut seen: HashMap<[u32; 3], u32> = HashMap::with_capacity(positions.len() / 3);
        // Faces stored more than once: (first copy, copies after it).
        let mut doubled: HashMap<u32, u32> = HashMap::new();
        // +0.0 and -0.0 are the same point.
        let key = |p: &Vec3| p.map(|c| if c == 0.0 { 0u32 } else { c.to_bits() });
        for (i, tri) in positions.as_chunks::<3>().0.iter().enumerate() {
            if i % 65536 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            if !tri.iter().flatten().all(|c| c.is_finite()) {
                continue;
            }
            let ids = [0, 1, 2].map(|i| {
                *index.entry(key(&tri[i])).or_insert_with(|| {
                    let p = tri[i];
                    vertices.push([
                        p[0] as f64 + offset[0] as f64,
                        p[1] as f64 + offset[1] as f64,
                        p[2] as f64 + offset[2] as f64,
                    ]);
                    (vertices.len() - 1) as u32
                })
            });
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                continue; // degenerate
            }
            // Later copies are not kept; whether the first stays is decided
            // below.
            let mut sorted = ids;
            sorted.sort_unstable();
            match seen.entry(sorted) {
                Entry::Vacant(e) => {
                    e.insert(triangles.len() as u32);
                    triangles.push(ids);
                }
                Entry::Occupied(e) => *doubled.entry(*e.get()).or_insert(0) += 1,
            }
        }
        drop(index);

        drop(seen);
        if !doubled.is_empty() {
            let mut doubled: Vec<(u32, u32)> = doubled.into_iter().map(|(t, more)| (t, more + 1)).collect();
            doubled.sort_unstable();
            let gone = Self::doubled_faces_to_drop(&triangles, &doubled, cancel)?;
            let mut drop = vec![false; triangles.len()];
            for (&(t, _), gone) in doubled.iter().zip(gone) {
                drop[t as usize] = gone;
            }
            let mut keep = drop.iter().map(|d| !d);
            triangles.retain(|_| keep.next().unwrap());
        }
        Some((vertices, triangles))
    }

    /// Which faces stored more than once (`doubled`: first copy and number
    /// of copies, sorted) lose their last copy too.
    ///
    /// Such faces are taken as regions, joined across edges where two of
    /// them meet and nothing else. A region that lies between two touching
    /// bodies (each stored its own copy of the face they share) goes,
    /// joining them, so long as every edge along its border is left used an
    /// even number of times. Any other region keeps one copy: one side of a
    /// body stored double-sided, a body stored twice (no border), or a
    /// double-sided body or sheet with an opening (an edge nothing else
    /// uses). Regions are decided one at a time, those with the most copies
    /// first, until none changes its mind.
    ///
    /// `None` if `cancel` was set.
    fn doubled_faces_to_drop(triangles: &[[u32; 3]], doubled: &[(u32, u32)], cancel: &AtomicBool) -> Option<Vec<bool>> {
        let stop = |i: usize| i.is_multiple_of(65536) && cancel.load(Ordering::Relaxed);
        let edges = |t: [u32; 3]| [0, 1, 2].map(|i| edge_key(t[i], t[(i + 1) % 3]));
        // Every edge of a doubled face, with the face (by its place in
        // `doubled`).
        let mut at: Vec<(u64, u32)> = doubled
            .iter()
            .enumerate()
            .flat_map(|(d, &(t, _))| edges(triangles[t as usize]).map(|k| (k, d as u32)))
            .collect();
        at.sort_unstable();
        // Uses of those edges by every copy of every face.
        let mut uses: HashMap<u64, u32> = HashMap::with_capacity(at.len());
        for &(k, d) in &at {
            *uses.entry(k).or_insert(0) += doubled[d as usize].1 - 1;
        }
        for (n, &t) in triangles.iter().enumerate() {
            if stop(n) {
                return None;
            }
            for k in edges(t) {
                if let Some(u) = uses.get_mut(&k) {
                    *u += 1;
                }
            }
        }
        // Per edge: uses by faces stored once.
        let others = |g: &[(u64, u32)]| uses[&g[0].0] - g.iter().map(|&(_, d)| doubled[d as usize].1).sum::<u32>();
        let mut regions = ParityUnion::new(doubled.len());
        for g in at.chunk_by(|x, y| x.0 == y.0) {
            if g.len() == 2 && others(g) == 0 {
                regions.union(g[0].1 as usize, g[1].1 as usize, false);
            }
        }
        let region: Vec<u32> = (0..doubled.len()).map(|d| regions.find(d).0 as u32).collect();
        drop(regions);
        // Regions that cannot go: with an edge nothing else uses.
        let mut fixed = vec![false; doubled.len()];
        // Border edges: uses by faces stored once, and each region's faces
        // on the edge.
        let mut border: Vec<(u32, Vec<(u32, u32)>)> = Vec::new();
        let mut borders_of: Vec<(u32, u32)> = Vec::new();
        for g in at.chunk_by(|x, y| x.0 == y.0) {
            let o = others(g);
            if o == 0 && g.len() == 1 {
                fixed[region[g[0].1 as usize] as usize] = true;
            } else if o > 0 || g.len() > 2 {
                let mut on: Vec<(u32, u32)> = g.iter().map(|&(_, d)| (region[d as usize], 1)).collect();
                on.sort_unstable();
                on.dedup_by(|x, y| {
                    let same = x.0 == y.0;
                    if same {
                        y.1 += x.1;
                    }
                    same
                });
                for &(r, _) in &on {
                    borders_of.push((r, border.len() as u32));
                }
                border.push((o, on));
            }
        }
        borders_of.sort_unstable();
        let mut order: Vec<u32> = borders_of.iter().map(|b| b.0).collect();
        order.dedup();
        order.retain(|&r| !fixed[r as usize]);
        // The most copies of any face in each region.
        let mut most_of = vec![0u32; doubled.len()];
        for (&(_, copies), &r) in doubled.iter().zip(&region) {
            most_of[r as usize] = most_of[r as usize].max(copies);
        }
        order.sort_by_key(|&r| (std::cmp::Reverse(most_of[r as usize]), r));
        let mut gone = vec![false; doubled.len()];
        for _ in 0..8 {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let mut changed = false;
            for &r in &order {
                let from = borders_of.partition_point(|b| b.0 < r);
                let even = borders_of[from..].iter().take_while(|b| b.0 == r).all(|&(_, e)| {
                    let (o, on) = &border[e as usize];
                    let kept: u32 = on.iter().filter(|&&(q, _)| q != r && !gone[q as usize]).map(|&(_, n)| n).sum();
                    (o + kept).is_multiple_of(2)
                });
                if gone[r as usize] != even {
                    gone[r as usize] = even;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        Some(region.iter().map(|&r| gone[r as usize]).collect())
    }

    /// Winds every triangle to face outward, as far as the mesh tells.
    ///
    /// 1. Triangles that share an edge with exactly one other triangle are
    ///    made to agree with it, so each connected shell is wound one way;
    ///    each shell keeps the direction most of its area already had.
    /// 2. Each shell's volume is measured with its openings capped.
    /// 3. Shells whose openings run along each other (a surface tessellated
    ///    in pieces along seams) form one part, wound to agree where they
    ///    meet.
    /// 4. Rays cast from each part, against all parts with their openings
    ///    capped, tell which parts it lies inside. An outermost part is
    ///    turned to face out. A part facing the other way from the one
    ///    around it is a void (or an island in one) and is turned along with
    ///    it: a body exported inside out has its voids inside out too. A part
    ///    facing the same way is a body of its own and faces out. Parts the
    ///    rays cannot judge are voids when facing inward (once the mesh as a
    ///    whole faces out) inside another part's bounding box.
    ///
    /// Shells too flat to have a volume, outside any part with one, follow
    /// the mesh as a whole. `None` if `cancel` was set.
    fn orient(&mut self, cancel: &AtomicBool) -> Option<()> {
        let count = self.triangles.len();
        if count == 0 || count >= 1 << 31 {
            return Some(());
        }
        let stop = || cancel.load(Ordering::Relaxed);
        // Every edge use: (edge key, triangle << 1 | goes from the lower
        // vertex index to the higher).
        let mut uses: Vec<(u64, u32)> = Vec::with_capacity(count * 3);
        for (t, tri) in self.triangles.iter().enumerate() {
            for i in 0..3 {
                let (a, b) = (tri[i], tri[(i + 1) % 3]);
                uses.push((edge_key(a, b), (t as u32) << 1 | (a < b) as u32));
            }
        }
        uses.sort_unstable();
        if stop() {
            return None;
        }
        let groups = || uses.chunk_by(|x, y| x.0 == y.0);
        let unpack = |u: u32| ((u >> 1) as usize, u & 1 == 1);

        // 1. Shells, and each triangle's turn relative to its shell's root.
        let mut shells = ParityUnion::new(count);
        for group in groups() {
            if let [(_, x), (_, y)] = group {
                let ((s, sd), (t, td)) = (unpack(*x), unpack(*y));
                // Two triangles agree when they run along the edge in
                // opposite directions.
                if s != t {
                    shells.union(s, t, sd == td);
                }
            }
        }
        let mut keep = vec![0.0f64; count];
        let mut turn = vec![0.0f64; count];
        let mut root = vec![0u32; count];
        let mut relative = vec![false; count];
        for t in 0..count {
            if t % 65536 == 0 && stop() {
                return None;
            }
            let (r, odd) = shells.find(t);
            root[t] = r as u32;
            relative[t] = odd;
            let area = self.area(t);
            if odd {
                turn[r] += area;
            } else {
                keep[r] += area;
            }
        }
        drop(shells);
        let mut flipped: Vec<bool> = (0..count)
            .map(|t| {
                let r = root[t] as usize;
                relative[t] != (turn[r] > keep[r])
            })
            .collect();
        drop((keep, turn, relative));

        // 2. Volume per shell, openings capped, and how shells meet.
        let mut sizes = vec![0u32; count];
        for &r in &root {
            sizes[r as usize] += 1;
        }
        let rims = self.shell_volumes(&uses, &root, &flipped, &sizes, cancel)?;
        drop(uses);
        let (lo, hi) = self.bounds();
        // The mesh as a whole is inside out.
        let inside_out = rims.volumes.iter().sum::<f64>() < -Self::tiny(lo, hi);

        // Shells of more than one triangle, numbered densely.
        let mut solid_of = vec![u32::MAX; count];
        let mut solids: Vec<Solid> = Vec::new();
        for t in 0..count {
            if t % 65536 == 0 && stop() {
                return None;
            }
            let r = root[t] as usize;
            if sizes[r] < 2 {
                continue;
            }
            if solid_of[r] == u32::MAX {
                solid_of[r] = solids.len() as u32;
                solids.push(Solid { volume: rims.volumes[r], flat: false, lo: [f64::INFINITY; 3], hi: [f64::NEG_INFINITY; 3] });
            }
            let solid = &mut solids[solid_of[r] as usize];
            for v in self.triangles[t] {
                let p = self.vertices[v as usize];
                for i in 0..3 {
                    solid.lo[i] = solid.lo[i].min(p[i]);
                    solid.hi[i] = solid.hi[i].max(p[i]);
                }
            }
        }
        drop(sizes);
        for solid in &mut solids {
            solid.flat = solid.volume.abs() <= Self::tiny(solid.lo, solid.hi);
        }
        // The solid a triangle belongs to.
        let solid_at = |t: usize| Some(solid_of[root[t] as usize]).filter(|&s| s != u32::MAX).map(|s| s as usize);

        // 3. Parts, each shell with its turn relative to its part.
        let mut joined = ParityUnion::new(solids.len());
        for &(a, b, turned) in &rims.links {
            let (a, b) = (solid_of[a as usize], solid_of[b as usize]);
            if a != u32::MAX && b != u32::MAX {
                joined.union(a as usize, b as usize, turned);
            }
        }
        let mut part_of = vec![0u32; solids.len()];
        let mut relative = vec![false; solids.len()];
        let mut part_at = vec![u32::MAX; solids.len()];
        let mut parts: Vec<Part> = Vec::new();
        for (i, solid) in solids.iter().enumerate() {
            let (r, turned) = joined.find(i);
            if part_at[r] == u32::MAX {
                part_at[r] = parts.len() as u32;
                parts.push(Part::new());
            }
            part_of[i] = part_at[r];
            relative[i] = turned;
            let part = &mut parts[part_at[r] as usize];
            part.volume += if turned { -solid.volume } else { solid.volume };
            if !solid.flat {
                part.size += solid.volume.abs();
            }
            for k in 0..3 {
                part.lo[k] = part.lo[k].min(solid.lo[k]);
                part.hi[k] = part.hi[k].max(solid.hi[k]);
            }
        }
        drop((joined, part_at));
        // Triangles to cast rays from: per part the biggest, and the ones
        // furthest out along each axis.
        for t in 0..count {
            if t % 65536 == 0 && stop() {
                return None;
            }
            let Some(s) = solid_at(t) else { continue };
            let part = &mut parts[part_of[s] as usize];
            let [a, b, c] = self.triangles[t].map(|v| self.vertices[v as usize]);
            let middle = [0, 1, 2].map(|i| (a[i] + b[i] + c[i]) / 3.0);
            let scores = [self.area(t), -middle[0], middle[0], -middle[1], middle[1], -middle[2], middle[2]];
            for (probe, score) in part.probes.iter_mut().zip(scores) {
                if score > probe.1 {
                    *probe = (t as u32, score);
                }
            }
        }
        // The part a triangle or cap belongs to, if it can hold others.
        let holder_of = |item: u32| {
            let s = if (item as usize) < count {
                solid_at(item as usize)?
            } else {
                let cap = &rims.caps[item as usize - count];
                Some(solid_of[cap.shell as usize]).filter(|&s| s != u32::MAX)? as usize
            };
            let p = part_of[s] as usize;
            (parts[p].size > 0.0).then_some(p)
        };

        // 4. Nesting: per part, how many parts hold it and the nearest one;
        // `None` where it could not be judged.
        let holders = parts.iter().filter(|p| p.size > 0.0).count();
        let mut nesting: Vec<Option<(usize, Option<usize>)>> = vec![None; parts.len()];
        if holders <= 1 {
            nesting.iter_mut().for_each(|n| *n = Some((0, None)));
        } else {
            let corners = |item: u32| -> [[f64; 3]; 3] {
                if (item as usize) < count {
                    self.triangles[item as usize].map(|v| self.vertices[v as usize])
                } else {
                    let cap = &rims.caps[item as usize - count];
                    [self.vertices[cap.a as usize], self.vertices[cap.b as usize], cap.middle]
                }
            };
            let items: Vec<u32> =
                (0..(count + rims.caps.len()) as u32).filter(|&i| holder_of(i).is_some()).collect();
            let grid = RayGrid::new(&items, &corners, lo, hi, cancel)?;
            drop(items);
            // Triangles tested, at most; the biggest parts are judged first.
            let mut budget: usize = 50_000_000;
            let mut order: Vec<usize> = (0..parts.len()).filter(|&p| parts[p].size > 0.0).collect();
            order.sort_by(|&a, &b| parts[b].size.total_cmp(&parts[a].size));
            'parts: for i in order {
                let mut probes: Vec<u32> = parts[i].probes.iter().map(|p| p.0).collect();
                probes.sort_unstable();
                probes.dedup();
                let (mut judged, mut votes) = (0, Vec::new());
                for t in probes {
                    // Rays start a hair inside the part, off its surface.
                    let s = solid_at(t as usize).unwrap();
                    let normal_out = !((parts[i].volume < 0.0) ^ relative[s] ^ flipped[t as usize]);
                    let inward = if normal_out { -1.0 } else { 1.0 };
                    match grid.holders(corners(t), inward, i, &corners, &holder_of, &mut budget, cancel) {
                        Cast::Stopped => break 'parts,
                        Cast::Grazed => {}
                        Cast::Inside(odd) => {
                            judged += 1;
                            votes.extend(odd);
                        }
                    }
                }
                if judged == 0 {
                    continue;
                }
                // Held by the parts every ray says so: bodies that only
                // overlap do not hold each other.
                votes.sort_unstable();
                let held: Vec<usize> =
                    votes.chunk_by(|a, b| a == b).filter(|run| run.len() == judged).map(|run| run[0]).collect();
                let parent = held.iter().copied().min_by(|&a, &b| parts[a].size.total_cmp(&parts[b].size));
                nesting[i] = Some((held.len(), parent));
            }
            if stop() {
                return None;
            }
        }

        // 5. Which parts are voids. Unjudged ones first, by their boxes.
        let mut void: Vec<Option<bool>> = vec![None; parts.len()];
        let mut budget: usize = 50_000_000;
        for i in 0..parts.len() {
            if nesting[i].is_some() || parts[i].size == 0.0 {
                continue;
            }
            let inward = (parts[i].volume < 0.0) != inside_out;
            let (lo, hi) = (parts[i].lo, parts[i].hi);
            let room = |p: &Part| (0..3).map(|k| p.hi[k] - p.lo[k]).product::<f64>();
            let enclosed = inward
                && parts.iter().enumerate().any(|(j, p)| {
                    budget = budget.saturating_sub(1);
                    budget == 0
                        || (j != i
                            && p.size > 0.0
                            && room(p) > room(&parts[i])
                            && (0..3).all(|k| p.lo[k] <= lo[k] && hi[k] <= p.hi[k]))
                });
            void[i] = Some(enclosed);
        }
        // Then each judged part after the one around it. Votes over bodies
        // that overlap need not nest neatly: a part around itself, through
        // others, counts as outermost.
        let mut seen = vec![false; parts.len()];
        let mut path = Vec::new();
        for start in 0..parts.len() {
            let mut i = start;
            while nesting[i].is_some() && void[i].is_none() && !seen[i] {
                seen[i] = true;
                path.push(i);
                match nesting[i].and_then(|n| n.1) {
                    Some(p) => i = p,
                    None => break,
                }
            }
            while let Some(i) = path.pop() {
                let parent = nesting[i].and_then(|n| n.1);
                void[i] = Some(match parent.and_then(|p| Some((p, void[p]?))) {
                    Some((p, holder)) if (parts[p].volume < 0.0) != (parts[i].volume < 0.0) => !holder,
                    _ => false,
                });
            }
        }
        for (t, flip) in flipped.iter_mut().enumerate() {
            *flip ^= match solid_at(t) {
                None => inside_out,
                Some(s) => {
                    let p = &parts[part_of[s] as usize];
                    relative[s]
                        ^ if p.size == 0.0 {
                            inside_out
                        } else {
                            (p.volume < 0.0) != void[part_of[s] as usize].unwrap_or(false)
                        }
                }
            };
        }
        for (tri, flip) in self.triangles.iter_mut().zip(flipped) {
            if flip {
                tri.swap(1, 2);
            }
        }
        Some(())
    }

    /// A volume too small to judge the direction of a shell spanning `lo..hi`.
    fn tiny(lo: [f64; 3], hi: [f64; 3]) -> f64 {
        let d2: f64 = (0..3).map(|i| (hi[i] - lo[i]).powi(2)).sum();
        1e-9 * d2.powf(1.5).max(1.0)
    }

    fn area(&self, t: usize) -> f64 {
        let [a, b, c] = self.triangles[t].map(|v| self.vertices[v as usize]);
        let (u, w) = ([0, 1, 2].map(|i| b[i] - a[i]), [0, 1, 2].map(|i| c[i] - a[i]));
        let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
        0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt()
    }

    fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in &self.vertices {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        (lo, hi)
    }

    /// Volume enclosed by each shell (indexed by the shell's root triangle),
    /// negative when it faces inward, with triangles in `flipped` turned,
    /// along with the caps over its openings and how shells meet there.
    /// Shells of one triangle are flat and get 0.
    ///
    /// A shell's openings (edges not matched by one running the other way:
    /// holes, cracks, T-junctions) are capped first, each connected rim with
    /// a fan to its own middle, so the volume does not depend on where it is
    /// measured from, and a flat opening adds nothing.
    ///
    /// `None` if `cancel` was set.
    fn shell_volumes(
        &self,
        uses: &[(u64, u32)],
        root: &[u32],
        flipped: &[bool],
        sizes: &[u32],
        cancel: &AtomicBool,
    ) -> Option<Rims> {
        let stop = |i: usize| i.is_multiple_of(65536) && cancel.load(Ordering::Relaxed);
        let mut six = vec![0.0f64; self.triangles.len()];
        let Some(&o) = self.vertices.first() else {
            return Some(Rims { volumes: six, caps: Vec::new(), links: Vec::new() });
        };
        // Measured around the first vertex to keep the sums small.
        let rel = |v: u32| sub(self.vertices[v as usize], o);
        let det = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| dot(a, cross(b, c));
        let counted = |t: usize| sizes[root[t] as usize] > 1;
        for (t, tri) in self.triangles.iter().enumerate() {
            if stop(t) {
                return None;
            }
            if counted(t) {
                let (b, c) = if flipped[t] { (tri[2], tri[1]) } else { (tri[1], tri[2]) };
                six[root[t] as usize] += det(rel(tri[0]), rel(b), rel(c));
            }
        }
        // Per shell and edge: uses from the lower vertex to the higher, minus
        // uses the other way. Zero everywhere on a closed, consistent shell.
        let mut rim: Vec<(u32, u64, i32)> = Vec::new();
        let mut net: Vec<(u32, i32)> = Vec::new();
        for (n, group) in uses.chunk_by(|x, y| x.0 == y.0).enumerate() {
            if stop(n) {
                return None;
            }
            net.clear();
            for &(_, u) in group {
                let t = (u >> 1) as usize;
                if counted(t) {
                    let up = (u & 1 == 1) != flipped[t];
                    net.push((root[t], if up { 1 } else { -1 }));
                }
            }
            if net.len() > 2 {
                net.sort_unstable_by_key(|&(shell, _)| shell);
            }
            for run in net.chunk_by(|x, y| x.0 == y.0) {
                let sum: i32 = run.iter().map(|&(_, d)| d).sum();
                if sum != 0 {
                    rim.push((run[0].0, group[0].0, sum));
                }
            }
        }
        let ends_of = |k: u64| ((k >> 32) as u32, k as u32);
        if rim.is_empty() {
            six.iter_mut().for_each(|v| *v /= 6.0);
            return Some(Rims { volumes: six, caps: Vec::new(), links: Vec::new() });
        }
        let links = self.rim_links(&rim, cancel)?;
        // Connected rims of each shell, through shared rim vertices.
        let mut node: HashMap<(u32, u32), u32> = HashMap::with_capacity(rim.len());
        let mut ends: Vec<(u32, u32)> = Vec::with_capacity(rim.len());
        for &(s, k, _) in &rim {
            let (a, b) = ends_of(k);
            let [a, b] = [a, b].map(|v| {
                let next = node.len() as u32;
                *node.entry((s, v)).or_insert(next)
            });
            ends.push((a, b));
        }
        let nodes = node.len();
        drop(node);
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let mut rims = ParityUnion::new(nodes);
        for &(a, b) in &ends {
            rims.union(a as usize, b as usize, false);
        }
        // Rim roots numbered densely, with the sum and count of their points.
        let mut dense = vec![u32::MAX; nodes];
        let mut middle: Vec<([f64; 3], u32)> = Vec::new();
        let mut rim_of = Vec::with_capacity(rim.len());
        for (&(_, k, _), &(a, _)) in rim.iter().zip(&ends) {
            let r = rims.find(a as usize).0;
            if dense[r] == u32::MAX {
                dense[r] = middle.len() as u32;
                middle.push(([0.0; 3], 0));
            }
            let m = &mut middle[dense[r] as usize];
            let (a, b) = ends_of(k);
            for v in [a, b] {
                let p = rel(v);
                (0..3).for_each(|i| m.0[i] += p[i]);
                m.1 += 1;
            }
            rim_of.push(dense[r]);
        }
        drop((rims, dense, ends));
        let middle: Vec<[f64; 3]> = middle.iter().map(|&(sum, n)| sum.map(|x| x / n as f64)).collect();
        let mut caps = Vec::new();
        for (&(s, k, n), &m) in rim.iter().zip(&rim_of) {
            let c = middle[m as usize];
            let (lo, hi) = ends_of(k);
            // `n` unmatched uses of lo -> hi, each capped by a triangle
            // running hi -> lo (negative `n`: the other way round).
            six[s as usize] += n as f64 * det(rel(hi), rel(lo), c);
            if n % 2 != 0 {
                caps.push(Cap { a: lo, b: hi, middle: [0, 1, 2].map(|i| c[i] + o[i]), shell: s });
            }
        }
        six.iter_mut().for_each(|v| *v /= 6.0);
        Some(Rims { volumes: six, caps, links })
    }

    /// Shells whose openings run along each other, through two or more
    /// shared rim vertices: (shell, shell, one is turned relative to the
    /// other). Rims of two shells meant to face the same way run opposite
    /// ways where they meet, as two halves of a seam do.
    fn rim_links(&self, rim: &[(u32, u64, i32)], cancel: &AtomicBool) -> Option<Vec<(u32, u32, bool)>> {
        // Per rim vertex and shell, the sum of the shell's rim directions
        // through it.
        let mut flow: Vec<(u32, u32, [f64; 3])> = Vec::with_capacity(rim.len() * 2);
        for &(s, k, n) in rim {
            let (a, b) = ((k >> 32) as u32, k as u32);
            let d = sub(self.vertices[b as usize], self.vertices[a as usize]);
            let l = dot(d, d).sqrt();
            if l > 0.0 {
                let d = d.map(|x| x * n as f64 / l);
                flow.push((a, s, d));
                flow.push((b, s, d));
            }
        }
        flow.sort_unstable_by_key(|f| (f.0, f.1));
        flow.dedup_by(|x, y| {
            let same = (x.0, x.1) == (y.0, y.1);
            if same {
                (0..3).for_each(|i| y.2[i] += x.2[i]);
            }
            same
        });
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let mut votes: HashMap<(u32, u32), (f64, u32)> = HashMap::new();
        for at in flow.chunk_by(|x, y| x.0 == y.0) {
            // Where more shells meet (two bodies touching along a face
            // each has, say) it is not clear which go together.
            if at.len() != 2 {
                continue;
            }
            for (i, x) in at.iter().enumerate() {
                for y in &at[i + 1..] {
                    let l = (dot(x.2, x.2) * dot(y.2, y.2)).sqrt();
                    if l > 1e-12 {
                        let v = votes.entry((x.1, y.1)).or_insert((0.0, 0));
                        v.0 += dot(x.2, y.2) / l;
                        v.1 += 1;
                    }
                }
            }
        }
        // Strongest first, so where links disagree the weaker give way.
        let mut links: Vec<((u32, u32), (f64, u32))> =
            votes.into_iter().filter(|&(_, (sum, n))| n >= 2 && sum.abs() >= 0.5 * n as f64).collect();
        links.sort_unstable_by(|a, b| b.1.0.abs().total_cmp(&a.1.0.abs()).then(a.0.cmp(&b.0)));
        Some(links.into_iter().map(|((a, b), (sum, _))| (a, b, sum > 0.0)).collect())
    }

    /// The segment where triangle `t` crosses height `z`, as (start edge,
    /// end edge). Walking the triangle in winding order, the segment runs from
    /// the edge that goes down through the plane to the edge that goes up, so
    /// outer loops come out counter-clockwise seen from above.
    fn cut(&self, t: usize, z: f64, inclusive: &[bool]) -> Option<(u64, u64)> {
        let tri = self.triangles[t];
        let above = tri.map(|v| {
            let vertex_z = self.vertices[v as usize][2];
            vertex_z > z || (vertex_z == z && inclusive[v as usize])
        });
        let mut down = None;
        let mut up = None;
        for i in 0..3 {
            let (a, b) = (i, (i + 1) % 3);
            match (above[a], above[b]) {
                (true, false) => down = Some(edge_key(tri[a], tri[b])),
                (false, true) => up = Some(edge_key(tri[a], tri[b])),
                _ => {}
            }
        }
        Some((down?, up?))
    }

    /// Where the edge `key` crosses height `z`, computed from the edge's
    /// endpoints in a fixed order so both neighbouring triangles agree.
    fn edge_point(&self, key: u64, z: f64) -> [f64; 2] {
        let (a, b, t) = self.edge_fraction(key, z);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }

    // Bambu Studio v02.09.02.62, TriangleMeshSlicer.cpp. Its transformed
    // endpoints are scaled floats. Interpolate between them in double
    // precision. A vertex lying on the plane uses integer truncation.
    fn grid_point(&self, key: u64, z: f64, grid: &Grid<'_>) -> [i64; 2] {
        let (a, b, t) = self.edge_fraction(key, z);
        [0, 1].map(|i| {
            let project =
                |x: f64| f64::from((x - grid.origin[i]) as f32 * grid.scale + grid.translation[i]);
            let a = project(a[i]);
            let b = project(b[i]);
            let local = if t == 0. {
                a as i64
            } else if t == 1. {
                b as i64
            } else {
                (a + (b - a) * t + 0.5).floor() as i64
            };
            grid.shift[i].saturating_add(local)
        })
    }

    fn edge_fraction(&self, key: u64, z: f64) -> ([f64; 3], [f64; 3], f64) {
        let (lo, hi) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
        let (a, b) = (self.vertices[lo], self.vertices[hi]);
        let dz = b[2] - a[2];
        let t = if dz.abs() < 1e-30 { 0.0 } else { ((z - a[2]) / dz).clamp(0.0, 1.0) };
        (a, b, t)
    }
}

/// A shell of more than one triangle, as `Welded::orient` sees it.
struct Solid {
    volume: f64,
    /// Too flat for its volume to tell which way it faces.
    flat: bool,
    lo: [f64; 3],
    hi: [f64; 3],
}

/// Shells joined at their openings, as `Welded::orient` sees them.
struct Part {
    /// Sum of its shells' volumes, each turned as it is relative to the
    /// part.
    volume: f64,
    /// Sum of the sizes of the volumes of its shells that are not flat: 0
    /// when it has none, and then it holds nothing.
    size: f64,
    lo: [f64; 3],
    hi: [f64; 3],
    /// Triangles to cast rays from, with the score that picked each.
    probes: [(u32, f64); 7],
}

impl Part {
    fn new() -> Self {
        Self {
            volume: 0.0,
            size: 0.0,
            lo: [f64::INFINITY; 3],
            hi: [f64::NEG_INFINITY; 3],
            probes: [(0, f64::NEG_INFINITY); 7],
        }
    }
}

/// One triangle of the fan capping a shell's opening: rim edge `a`-`b` and
/// the rim's middle.
struct Cap {
    a: u32,
    b: u32,
    middle: [f64; 3],
    /// The shell, by its root triangle.
    shell: u32,
}

/// What [`Welded::shell_volumes`] finds.
struct Rims {
    /// Per shell root triangle.
    volumes: Vec<f64>,
    /// The fans capping openings, one triangle per odd unmatched use.
    caps: Vec<Cap>,
    /// See [`Welded::rim_links`].
    links: Vec<(u32, u32, bool)>,
}

/// What one ray cast found.
enum Cast {
    /// The parts crossed an odd number of times.
    Inside(Vec<usize>),
    /// Every ray tried grazed an edge or started on a surface.
    Grazed,
    /// Out of budget, or cancelled.
    Stopped,
}

/// Triangles seen along one fixed direction, a little off vertical, and
/// binned in grids across it, to find the triangles a ray in that direction
/// crosses. The finest grid has cells about as big as a typical triangle;
/// each coarser one is 8 times coarser, and a triangle goes in the finest
/// grid where it touches few cells. Only cells holding something are kept.
struct RayGrid {
    dir: [f64; 3],
    u: [f64; 3],
    v: [f64; 3],
    origin: [f64; 2],
    cell: f64,
    levels: u32,
    /// Cells holding something, sorted, and what each holds:
    /// `items[start[i]..start[i + 1]]`.
    keys: Vec<u64>,
    start: Vec<u32>,
    items: Vec<u32>,
    /// Distances below this are taken as zero.
    eps: f64,
    /// How far inside a part its rays start.
    nudge: f64,
}

impl RayGrid {
    /// Cells a triangle may touch in its grid.
    const MAX_CELLS: usize = 64;

    /// `None` if `cancel` was set.
    fn new(
        items: &[u32],
        corners: &impl Fn(u32) -> [[f64; 3]; 3],
        lo: [f64; 3],
        hi: [f64; 3],
        cancel: &AtomicBool,
    ) -> Option<Self> {
        let norm = |a: [f64; 3]| {
            let l = dot(a, a).sqrt();
            a.map(|x| x / l)
        };
        // Tilted so that no face or edge along the axes is seen edge-on,
        // and walls stay thin seen from it.
        let dir = norm([0.0123, 0.0171, 1.0]);
        let u = norm(cross(dir, [1.0, 0.0, 0.0]));
        let v = cross(dir, u);
        let flat = |item: u32| corners(item).map(|p| [dot(p, u), dot(p, v)]);
        let (mut glo, mut ghi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let mut spans: Vec<f64> = Vec::with_capacity(items.len());
        for &item in items {
            let t = flat(item);
            let (l, h) = bbox2(t);
            for i in 0..2 {
                glo[i] = glo[i].min(l[i]);
                ghi[i] = ghi[i].max(h[i]);
            }
            spans.push((h[0] - l[0]).max(h[1] - l[1]));
        }
        let extent = (ghi[0] - glo[0]).max(ghi[1] - glo[1]).max(1e-12);
        let typical = if spans.is_empty() {
            extent
        } else {
            let mid = spans.len() / 2;
            *spans.select_nth_unstable_by(mid, f64::total_cmp).1
        };
        drop(spans);
        let cell = typical.max(extent / (1 << 20) as f64).max(1e-12);
        let mut levels = 0;
        while levels < 12 && cell * 8f64.powi(levels as i32) < extent {
            levels += 1;
        }
        let diag = dot(sub(hi, lo), sub(hi, lo)).sqrt().max(1.0);
        let mut grid = Self {
            dir,
            u,
            v,
            origin: glo,
            cell,
            levels,
            keys: Vec::new(),
            start: Vec::new(),
            items: Vec::new(),
            eps: 1e-9 * diag,
            nudge: 1e-6 * diag,
        };
        let mut entries: Vec<(u64, u32)> = Vec::with_capacity(items.len() * 2);
        for (n, &item) in items.iter().enumerate() {
            if n % 65536 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let t = flat(item);
            let (l, h) = bbox2(t);
            'levels: for level in 0..=levels {
                let size = grid.size(level);
                let slack = size * 1e-6;
                let last = level == levels;
                let (y0, y1) = (grid.at(l, level)[1], grid.at(h, level)[1]);
                let from = entries.len();
                for y in y0..=y1 {
                    let band = grid.origin[1] + y as f64 * size;
                    let Some((xl, xh)) = row_span(t, band - slack, band + size + slack) else { continue };
                    let (x0, x1) = (grid.at([xl - slack, 0.0], level)[0], grid.at([xh + slack, 0.0], level)[0]);
                    for x in x0..=x1 {
                        entries.push((Self::key(level, x, y), item));
                    }
                    if entries.len() - from > Self::MAX_CELLS && !last {
                        entries.truncate(from);
                        continue 'levels;
                    }
                }
                break;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        entries.sort_unstable();
        grid.items = entries.iter().map(|e| e.1).collect();
        let mut at = 0;
        for run in entries.chunk_by(|a, b| a.0 == b.0) {
            grid.keys.push(run[0].0);
            grid.start.push(at);
            at += run.len() as u32;
        }
        grid.start.push(at);
        Some(grid)
    }

    fn size(&self, level: u32) -> f64 {
        self.cell * 8f64.powi(level as i32)
    }

    /// The cell holding `p` in grid `level`.
    fn at(&self, p: [f64; 2], level: u32) -> [u64; 2] {
        let size = self.size(level);
        [0, 1].map(|i| (((p[i] - self.origin[i]) / size).floor().max(0.0) as u64).min((1 << 28) - 1))
    }

    fn key(level: u32, x: u64, y: u64) -> u64 {
        (level as u64) << 56 | x << 28 | y
    }

    /// The parts a point on triangle `from` (moved a hair along its normal
    /// times `inward`) lies inside: the ones a ray from it crosses an odd
    /// number of times, leaving out `own`. Tries a few points on the
    /// triangle until one ray neither grazes an edge nor starts on a
    /// surface. Each triangle tested takes one from `budget`.
    #[allow(clippy::too_many_arguments)]
    fn holders(
        &self,
        from: [[f64; 3]; 3],
        inward: f64,
        own: usize,
        corners: &impl Fn(u32) -> [[f64; 3]; 3],
        part_of: &impl Fn(u32) -> Option<usize>,
        budget: &mut usize,
        cancel: &AtomicBool,
    ) -> Cast {
        let [a, b, c] = from;
        let n = cross(sub(b, a), sub(c, a));
        let l = dot(n, n).sqrt();
        let shift = if l > 0.0 { n.map(|x| x * inward * self.nudge / l) } else { [0.0; 3] };
        let mut hits: Vec<usize> = Vec::new();
        'points: for w in [[1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0], [0.5, 0.3, 0.2], [0.2, 0.5, 0.3], [0.3, 0.2, 0.5]] {
            let p = [0, 1, 2].map(|i| a[i] * w[0] + b[i] * w[1] + c[i] * w[2] + shift[i]);
            let q = [dot(p, self.u), dot(p, self.v)];
            hits.clear();
            for level in 0..=self.levels {
                let [x, y] = self.at(q, level);
                let Ok(i) = self.keys.binary_search(&Self::key(level, x, y)) else { continue };
                for &item in &self.items[self.start[i] as usize..self.start[i + 1] as usize] {
                    let Some(part) = part_of(item) else { continue };
                    if part == own {
                        continue;
                    }
                    let Some(left) = budget.checked_sub(1) else { return Cast::Stopped };
                    *budget = left;
                    if left % (1 << 20) == 0 && cancel.load(Ordering::Relaxed) {
                        return Cast::Stopped;
                    }
                    let [ta, tb, tc] = corners(item);
                    let [pa, pb, pc] = [ta, tb, tc].map(|p| [dot(p, self.u) - q[0], dot(p, self.v) - q[1]]);
                    let area = cross2(pa, pb) + cross2(pb, pc) + cross2(pc, pa);
                    if area.abs() < 1e-18 {
                        continue; // seen edge-on
                    }
                    let l = [cross2(pb, pc) / area, cross2(pc, pa) / area, cross2(pa, pb) / area];
                    const EDGE: f64 = 1e-9;
                    if l.iter().any(|&x| x < -EDGE) {
                        continue;
                    }
                    if l.iter().any(|&x| x <= EDGE) {
                        continue 'points; // grazes an edge or a corner
                    }
                    let m = cross(sub(tb, ta), sub(tc, ta));
                    let t = dot(m, sub(ta, p)) / dot(m, self.dir);
                    if t.abs() <= self.eps {
                        continue 'points; // starts on that surface
                    }
                    if t > 0.0 {
                        hits.push(part);
                    }
                }
            }
            hits.sort_unstable();
            return Cast::Inside(hits.chunk_by(|a, b| a == b).filter(|r| r.len() % 2 == 1).map(|r| r[0]).collect());
        }
        Cast::Grazed
    }
}

/// Bounding box of a triangle seen flat.
fn bbox2(t: [[f64; 2]; 3]) -> ([f64; 2], [f64; 2]) {
    let lo = [0, 1].map(|i| t[0][i].min(t[1][i]).min(t[2][i]));
    let hi = [0, 1].map(|i| t[0][i].max(t[1][i]).max(t[2][i]));
    (lo, hi)
}

/// How far triangle `t` (seen flat) reaches across, within rows `lo..hi`.
fn row_span(t: [[f64; 2]; 3], lo: f64, hi: f64) -> Option<(f64, f64)> {
    let (mut from, mut to) = (f64::INFINITY, f64::NEG_INFINITY);
    // The part of the triangle within the rows is bounded by its edges cut
    // to them.
    for e in 0..3 {
        let (p, q) = (t[e], t[(e + 1) % 3]);
        let (a, b) = if p[1] <= q[1] { (p, q) } else { (q, p) };
        if b[1] < lo || a[1] > hi {
            continue;
        }
        let rise = b[1] - a[1];
        for y in [a[1].max(lo), b[1].min(hi)] {
            let x = if rise > 0.0 { a[0] + (b[0] - a[0]) * ((y - a[1]) / rise).clamp(0.0, 1.0) } else { a[0] };
            from = from.min(x);
            to = to.max(x);
        }
        if rise == 0.0 {
            from = from.min(b[0]);
            to = to.max(b[0]);
        }
    }
    (from <= to).then_some((from, to))
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Union-find that also keeps, for each item, whether it is turned relative
/// to its set's root.
struct ParityUnion {
    parent: Vec<u32>,
    /// Turned relative to the parent.
    odd: Vec<bool>,
    size: Vec<u32>,
}

impl ParityUnion {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count as u32).collect(),
            odd: vec![false; count],
            size: vec![1; count],
        }
    }

    /// The root of `x`'s set, and whether `x` is turned relative to it.
    fn find(&mut self, x: usize) -> (usize, bool) {
        let (mut root, mut odd) = (x, false);
        while self.parent[root] as usize != root {
            odd ^= self.odd[root];
            root = self.parent[root] as usize;
        }
        // Point the whole path straight at the root.
        let mut at = x;
        while at != root {
            let next = self.parent[at] as usize;
            let step = self.odd[at];
            self.parent[at] = root as u32;
            self.odd[at] = odd;
            odd ^= step;
            at = next;
        }
        (root, self.odd[x] && x != root)
    }

    /// Puts `a` and `b` in one set, with `a` turned relative to `b` when
    /// `turned`. Ignored if that contradicts what is already known.
    fn union(&mut self, a: usize, b: usize, turned: bool) {
        let ((ra, oa), (rb, ob)) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let (big, small) = if self.size[ra] >= self.size[rb] { (ra, rb) } else { (rb, ra) };
        self.parent[small] = big as u32;
        self.odd[small] = oa ^ ob ^ turned;
        self.size[big] += self.size[small];
    }
}

fn edge_key(a: u32, b: u32) -> u64 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    ((lo as u64) << 32) | hi as u64
}

/// Segment indices grouped by an edge key, as linked lists threaded through
/// `next`, so a non-manifold edge can lead to several segments.
struct ByKey {
    head: HashMap<u64, u32>,
    next: Vec<u32>,
}

impl ByKey {
    const END: u32 = u32::MAX;

    fn new(keys: impl ExactSizeIterator<Item = u64>) -> Self {
        let mut head = HashMap::with_capacity(keys.len());
        let mut next = vec![Self::END; keys.len()];
        for (i, k) in keys.enumerate() {
            if let Some(previous) = head.insert(k, i as u32) {
                next[i] = previous;
            }
        }
        Self { head, next }
    }

    fn first_unused(&self, key: u64, used: &[bool]) -> Option<usize> {
        let mut i = *self.head.get(&key)?;
        while i != Self::END {
            if !used[i as usize] {
                return Some(i as usize);
            }
            i = self.next[i as usize];
        }
        None
    }

    /// More than one segment shares `key`.
    fn shared(&self, key: u64) -> bool {
        self.head.get(&key).is_some_and(|&i| self.next[i as usize] != Self::END)
    }

    /// Some segment listed under `key` has `other` as its other end.
    fn links(&self, key: u64, other: u64, segments: &[(u64, u64)], other_end: fn(&(u64, u64)) -> u64) -> bool {
        let mut i = self.head.get(&key).copied().unwrap_or(Self::END);
        while i != Self::END {
            if other_end(&segments[i as usize]) == other {
                return true;
            }
            i = self.next[i as usize];
        }
        false
    }
}

/// Joins directed segments that share edges into polylines.
fn chain(
    segments: &[(u64, u64)],
    point: impl Fn(u64) -> [f64; 2],
    mut detail: Option<&mut Vec<Vec<OmittedPoint>>>,
    mut grid: Option<&mut Vec<Vec<u64>>>,
) -> Vec<Polyline> {
    let by_start = ByKey::new(segments.iter().map(|s| s.0));
    let by_end = ByKey::new(segments.iter().map(|s| s.1));
    let mut used = vec![false; segments.len()];
    let mut loops: Vec<Vec<u64>> = Vec::new();
    let mut open: Vec<Vec<u64>> = Vec::new();
    for first in 0..segments.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let (start_key, mut end) = segments[first];
        let mut keys = vec![start_key, end];
        let mut closed = false;
        // A key shared by several segments (non-manifold edges, objects
        // touching along an edge) can make one walk pass through it twice.
        let mut branched = false;
        // Forward.
        loop {
            if end == start_key {
                keys.pop();
                closed = true;
                break;
            }
            branched |= by_start.shared(end);
            let Some(n) = by_start.first_unused(end, &used) else { break };
            used[n] = true;
            end = segments[n].1;
            keys.push(end);
        }
        // Backward, for chains that could not be closed going forward.
        if !closed {
            let mut head = Vec::new();
            let mut start = start_key;
            loop {
                branched |= by_end.shared(start);
                let Some(p) = by_end.first_unused(start, &used) else { break };
                used[p] = true;
                start = segments[p].0;
                head.push(start);
                if start == end {
                    break;
                }
            }
            head.reverse();
            head.extend(keys);
            keys = head;
            if keys.len() > 2 && keys.first() == keys.last() {
                keys.pop();
                closed = true;
            }
        }
        match (closed, branched) {
            (true, true) => loops.extend(split_at_repeats(keys)),
            (true, false) => loops.push(keys),
            (false, _) => open.push(keys),
        }
    }
    // An open chain can carry whole loops it picked up through a shared key
    // (objects touching along an edge): move those out first.
    let mut joined = Vec::new();
    if !open.is_empty() {
        let mut rest = Vec::with_capacity(open.len());
        for keys in open {
            let keys = split_cycles(keys, &mut loops);
            if keys.len() >= 2 {
                rest.push(keys);
            }
        }
        // Chains broken where triangles are wound the wrong way meet end to
        // end, but in opposite directions.
        open = join_open(rest, &mut joined);
        // Where a vertex lies on another triangle's edge (a T-junction), the
        // two sides are cut on different edges: their chains end and start
        // within a hair of each other.
        open = join_near(open, &point, &mut loops);
    }

    let to_points = |keys: &[u64]| keys.iter().map(|&k| point(k)).collect::<Vec<[f64; 2]>>();
    struct Loop {
        points: Vec<[f64; 2]>,
        omitted: Vec<OmittedPoint>,
        keys: Vec<u64>,
        settled: bool,
    }

    impl Loop {
        fn reverse(&mut self) {
            self.points.reverse();
            self.omitted.reverse();
            self.keys.reverse();
            for point in &mut self.omitted {
                point.before = self.points.len() - point.before;
            }
        }
    }

    let simplify_loop = |points, mut keys: Vec<u64>, settled| {
        let mut omitted = Vec::new();
        let points = reduce(
            points,
            true,
            detail.is_some().then_some(&mut omitted),
            grid.is_some().then_some(&mut keys),
        )?;
        let keys = if grid.is_some() { keys } else { Vec::new() };
        Some(Loop {
            points,
            omitted,
            keys,
            settled,
        })
    };
    let mut closed = Vec::with_capacity(loops.len() + joined.len());
    for keys in loops {
        if let Some(ring) = simplify_loop(to_points(&keys), keys, true) {
            closed.push(ring);
        }
    }
    for keys in joined.into_iter().flat_map(split_at_repeats) {
        let points = to_points(&keys);
        // A joined loop is walked in no particular direction. Take the
        // mesh's direction where most of the loop (by length) agrees on it.
        let (mut with, mut against) = (0.0, 0.0);
        for i in 0..keys.len() {
            let (a, b) = (keys[i], keys[(i + 1) % keys.len()]);
            let (p, q) = (points[i], points[(i + 1) % keys.len()]);
            let length = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
            if by_start.links(a, b, segments, |s| s.1) {
                with += length;
            } else if by_start.links(b, a, segments, |s| s.1) {
                against += length;
            }
        }
        let clear = 2.0 * (with + against) / 3.0;
        let settled = with >= clear || against >= clear;
        if let Some(mut ring) = simplify_loop(points, keys, settled) {
            if against >= clear && against > 0.0 {
                ring.reverse();
            }
            closed.push(ring);
        }
    }
    // Loops whose own segments are split about evenly (badly wound meshes)
    // get their direction from how deeply they nest inside the others:
    // outer loops counter-clockwise, holes clockwise.
    if closed.iter().any(|ring| !ring.settled) {
        let rows = EdgeRows::new(closed.iter().map(|ring| ring.points.as_slice()));
        for (i, ring) in closed.iter_mut().enumerate() {
            if ring.settled {
                continue;
            }
            let Some(odd) = rows.depth_is_odd(&ring.points, i) else {
                continue;
            };
            if (signed_area(&ring.points) > 0.0) == odd {
                ring.reverse();
            }
        }
    }

    let narrow = |points: Vec<[f64; 2]>| points.into_iter().map(|p| [p[0] as f32, p[1] as f32]).collect();
    let mut out: Vec<Polyline> = closed
        .into_iter()
        .map(|ring| {
            if let Some(layers) = detail.as_deref_mut() {
                layers.push(ring.omitted);
            }
            if let Some(keys) = grid.as_deref_mut() {
                keys.push(ring.keys);
            }
            Polyline {
                points: narrow(ring.points),
                closed: true,
            }
        })
        .collect();
    for keys in open {
        if let Some(points) = simplify(to_points(&keys), false) {
            if let Some(layers) = detail.as_deref_mut() {
                layers.push(Vec::new());
            }
            if let Some(keys) = grid.as_deref_mut() {
                keys.push(Vec::new());
            }
            out.push(Polyline {
                points: narrow(points),
                closed: false,
            });
        }
    }
    out
}

/// Joins open chains, each end to the nearest start within a hair of it,
/// into longer chains or loops (pushed onto `loops`). Returns the rest.
fn join_near(chains: Vec<Vec<u64>>, point: &impl Fn(u64) -> [f64; 2], loops: &mut Vec<Vec<u64>>) -> Vec<Vec<u64>> {
    let n = chains.len();
    if n == 0 {
        return chains;
    }
    let starts: Vec<[f64; 2]> = chains.iter().map(|c| point(c[0])).collect();
    let ends: Vec<[f64; 2]> = chains.iter().map(|c| point(c[c.len() - 1])).collect();
    let extent = starts.iter().chain(&ends).fold(0.0f64, |m, p| m.max(p[0].abs()).max(p[1].abs()));
    // Well above where single-precision vertices put a point that is meant
    // to lie on an edge; well below anything printable.
    let hair = (extent * 1e-6).max(1e-6);
    let cell = |p: [f64; 2]| [(p[0] / hair).floor() as i64, (p[1] / hair).floor() as i64];
    let mut grid: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (j, &p) in starts.iter().enumerate() {
        grid.entry(cell(p)).or_default().push(j);
    }
    // (distance, end of, start of), nearest first.
    let mut near: Vec<(f64, usize, usize)> = Vec::new();
    for (i, &e) in ends.iter().enumerate() {
        let c = cell(e);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &j in grid.get(&[c[0] + dx, c[1] + dy]).into_iter().flatten() {
                    let d = (starts[j][0] - e[0]).hypot(starts[j][1] - e[1]);
                    if d <= hair {
                        near.push((d, i, j));
                    }
                }
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let (mut next, mut has_prev) = (vec![usize::MAX; n], vec![false; n]);
    for (_, i, j) in near {
        if next[i] == usize::MAX && !has_prev[j] {
            next[i] = j;
            has_prev[j] = true;
        }
    }
    let mut chains: Vec<Option<Vec<u64>>> = chains.into_iter().map(Some).collect();
    let follow = |from: usize, chains: &mut Vec<Option<Vec<u64>>>| {
        let mut keys = chains[from].take().unwrap();
        let mut at = next[from];
        while at != usize::MAX {
            let Some(more) = chains[at].take() else { break };
            keys.extend_from_slice(&more[1..]);
            at = next[at];
        }
        (keys, at == from)
    };
    let mut still_open = Vec::new();
    // Chains no other leads into, then what is left: loops.
    for first in (0..n).filter(|&i| !has_prev[i]).chain(0..n) {
        if chains[first].is_none() {
            continue;
        }
        let (mut keys, closed) = follow(first, &mut chains);
        if closed {
            keys.pop();
            loops.push(keys);
        } else {
            still_open.push(keys);
        }
    }
    still_open
}

/// The edges of a plane's closed loops in horizontal bands, to count how
/// many loops enclose a point without testing every loop.
struct EdgeRows {
    y0: f64,
    row_height: f64,
    /// Per band, the edges reaching into it.
    rows: Vec<Vec<BandEdge>>,
}

/// Loop index, edge start, edge end.
type BandEdge = (usize, [f64; 2], [f64; 2]);

impl EdgeRows {
    /// Points this close to an outline are on it.
    const ON_OUTLINE: f64 = 1e-6;

    fn new<'a>(loops: impl Iterator<Item = &'a [[f64; 2]]> + Clone) -> Self {
        let edges: usize = loops.clone().map(<[_]>::len).sum();
        let (mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in loops.clone().flatten() {
            y0 = y0.min(p[1]);
            y1 = y1.max(p[1]);
        }
        // About sqrt(edges) bands, but fewer when many edges are tall, so
        // that copying each edge into every band it spans stays within
        // about 16 entries per edge.
        let height = (y1 - y0).max(1e-9);
        let spans: f64 = loops
            .clone()
            .flat_map(|p| (0..p.len()).map(move |i| (p[i][1] - p[(i + 1) % p.len()][1]).abs()))
            .sum::<f64>()
            / height;
        let count = (edges as f64).sqrt().min(15.0 * edges as f64 / spans.max(1e-9));
        let count = (count.ceil() as usize).clamp(1, 4096);
        let row_height = height / count as f64;
        let mut rows = vec![Vec::new(); count];
        let row = |y: f64| (((y - y0) / row_height).floor().max(0.0) as usize).min(count - 1);
        for (l, points) in loops.enumerate() {
            for i in 0..points.len() {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                // Widened so a point within ON_OUTLINE of the edge finds it.
                let lo = row(a[1].min(b[1]) - Self::ON_OUTLINE);
                let hi = row(a[1].max(b[1]) + Self::ON_OUTLINE);
                for r in &mut rows[lo..=hi] {
                    r.push((l, a, b));
                }
            }
        }
        Self { y0, row_height, rows }
    }

    /// Whether loop `skip` (with these `points`) sits inside an odd number of
    /// the other loops, judged at the first of its edge midpoints that is
    /// not on another outline. `None` if all of the tried ones are.
    fn depth_is_odd(&self, points: &[[f64; 2]], skip: usize) -> Option<bool> {
        let n = points.len();
        'candidates: for i in 0..n.min(32) {
            let (a, b) = (points[i], points[(i + 1) % n]);
            let p = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            let r = (((p[1] - self.y0) / self.row_height).floor().max(0.0) as usize).min(self.rows.len() - 1);
            // Crossings of a ray towards +x: the total over all other loops
            // is odd exactly when an odd number of them contain `p`.
            let mut odd = false;
            for &(l, c, d) in &self.rows[r] {
                if l == skip {
                    continue;
                }
                if segment_distance(p, c, d) <= Self::ON_OUTLINE {
                    continue 'candidates;
                }
                if (c[1] > p[1]) != (d[1] > p[1]) && c[0] + (p[1] - c[1]) / (d[1] - c[1]) * (d[0] - c[0]) > p[0] {
                    odd = !odd;
                }
            }
            return Some(odd);
        }
        None
    }
}

/// Splits a closed loop that passes through the same key more than once
/// (a figure eight) into simple loops.
fn split_at_repeats(keys: Vec<u64>) -> Vec<Vec<u64>> {
    let mut out = Vec::new();
    // What is left once the inner cycles are out closes on itself too.
    let rest = split_cycles(keys, &mut out);
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Moves every stretch of `keys` that comes back to a key it already passed
/// into `cycles`, and returns what is left, which visits each key once.
fn split_cycles(keys: Vec<u64>, cycles: &mut Vec<Vec<u64>>) -> Vec<u64> {
    let mut stack: Vec<u64> = Vec::with_capacity(keys.len());
    let mut at: HashMap<u64, usize> = HashMap::with_capacity(keys.len());
    for k in keys {
        if let Some(&i) = at.get(&k) {
            let cycle: Vec<u64> = stack.drain(i..).collect();
            for c in &cycle {
                at.remove(c);
            }
            cycles.push(cycle);
        }
        at.insert(k, stack.len());
        stack.push(k);
    }
    stack
}

/// Joins open chains whose ends share a key, reversing chains as needed.
/// Chains that close up move to `loops` (in no particular direction); the
/// rest are returned.
fn join_open(mut chains: Vec<Vec<u64>>, loops: &mut Vec<Vec<u64>>) -> Vec<Vec<u64>> {
    let mut ends: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, c) in chains.iter().enumerate() {
        ends.entry(c[0]).or_default().push(i);
        ends.entry(c[c.len() - 1]).or_default().push(i);
    }
    let mut taken = vec![false; chains.len()];
    let mut still_open = Vec::new();
    for i in 0..chains.len() {
        if taken[i] {
            continue;
        }
        taken[i] = true;
        let mut keys = std::mem::take(&mut chains[i]);
        // Grow at the end, then (reversed) at the start, then turn back.
        for _ in 0..2 {
            loop {
                let tail = keys[keys.len() - 1];
                if keys.len() > 2 && keys[0] == tail {
                    break;
                }
                let next = ends.get(&tail).and_then(|c| c.iter().copied().find(|&j| !taken[j]));
                let Some(j) = next else { break };
                taken[j] = true;
                let mut other = std::mem::take(&mut chains[j]);
                if other[0] != tail {
                    other.reverse();
                }
                keys.extend_from_slice(&other[1..]);
            }
            keys.reverse();
        }
        if keys.len() > 2 && keys[0] == keys[keys.len() - 1] {
            keys.pop();
            loops.push(keys);
        } else {
            still_open.push(keys);
        }
    }
    still_open
}

/// Drops repeated points and points within a nanometre of the outline through
/// their neighbours (Douglas-Peucker), so the result is never more than that
/// away from the input. Returns `None` for degenerate results.
fn simplify(points: Vec<[f64; 2]>, closed: bool) -> Option<Vec<[f64; 2]>> {
    reduce(points, closed, None, None)
}

fn reduce(
    points: Vec<[f64; 2]>,
    closed: bool,
    omitted: Option<&mut Vec<OmittedPoint>>,
    mut keys: Option<&mut Vec<u64>>,
) -> Option<Vec<[f64; 2]>> {
    const SAME: f64 = 1e-9;
    let dist2 = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);

    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for (i, p) in points.into_iter().enumerate() {
        if pts.last().is_none_or(|&q| dist2(p, q) > SAME * SAME) {
            if let Some(k) = keys.as_deref_mut() {
                k[pts.len()] = k[i];
            }
            pts.push(p);
        }
    }
    if closed {
        while pts.len() > 1 && dist2(pts[0], pts[pts.len() - 1]) <= SAME * SAME {
            pts.pop();
        }
    }
    let n = pts.len();
    let enough = if closed { 3 } else { 2 };
    if n < enough {
        return None;
    }

    let mut keep = vec![false; n];
    if closed {
        // Anchor on two points that are certainly corners: the lowest point
        // in (x, y) order, which is on the convex hull, and the point
        // farthest from it.
        let lowest = (0..n)
            .min_by(|&i, &j| pts[i][0].total_cmp(&pts[j][0]).then(pts[i][1].total_cmp(&pts[j][1])))
            .unwrap();
        pts.rotate_left(lowest);
        // Keep all simplification candidates, including the vertices
        // later recorded in omitted, in the same cyclic order.
        if let Some(k) = keys {
            k.truncate(n);
            k.rotate_left(lowest);
        }
        let far = (1..n).max_by(|&i, &j| dist2(pts[0], pts[i]).total_cmp(&dist2(pts[0], pts[j]))).unwrap();
        keep[0] = true;
        keep[far] = true;
        douglas_peucker(&pts, 0, far, &mut keep);
        douglas_peucker(&pts, far, n, &mut keep); // index n is point 0 again
    } else {
        keep[0] = true;
        keep[n - 1] = true;
        douglas_peucker(&pts, 0, n - 1, &mut keep);
    }
    if let Some(omitted) = omitted {
        for (i, (&kept, &point)) in keep.iter().zip(&pts).enumerate() {
            if !kept {
                omitted.push(OmittedPoint {
                    before: i - omitted.len(),
                    point: point.map(|v| v as f32),
                });
            }
        }
    }
    let pts: Vec<[f64; 2]> = pts.into_iter().zip(keep).filter_map(|(p, k)| k.then_some(p)).collect();
    (pts.len() >= enough && (!closed || signed_area(&pts).abs() > 1e-12)).then_some(pts)
}

/// Marks in `keep` the points strictly between `first` and `last` (indices
/// wrap around `points`) needed to stay within the tolerance.
fn douglas_peucker(points: &[[f64; 2]], first: usize, last: usize, keep: &mut [bool]) {
    const TOLERANCE: f64 = 1e-6; // mm
    let at = |i: usize| points[i % points.len()];
    let mut stack = vec![(first, last)];
    while let Some((a, c)) = stack.pop() {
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
        if let Some(i) = worst {
            keep[i] = true;
            stack.push((a, i));
            stack.push((i, c));
        }
    }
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
    fn open_mesh_is_never_turned_inside_out() {
        // A slab with a column on it, both missing their bottom faces: open,
        // but wound correctly. The volume measured from the column's first
        // vertex is negative; the loops must still come out counter-clockwise.
        let mut slab = Mesh::cuboid([0.0; 3], [100.0, 100.0, 2.0]);
        let mut column = Mesh::cuboid([45.0, 45.0, 2.0], [55.0, 55.0, 102.0]);
        for m in [&mut slab, &mut column] {
            m.positions.drain(..6); // triangles 0 and 1: the bottom face
        }
        for order in [[&column, &slab], [&slab, &column]] {
            let positions: Vec<Vec3> = order.iter().flat_map(|m| m.positions.iter().copied()).collect();
            let cuts = slice_mesh(&positions, [0.0; 3], &[1.0, 50.0]);
            assert!(approx(signed_area(&cuts[0][0].points) as f32, 10_000.0, 1e-2), "{:?}", cuts[0]);
            assert!(approx(signed_area(&cuts[1][0].points) as f32, 100.0, 1e-3), "{:?}", cuts[1]);
        }
    }

    #[test]
    fn touching_shells_with_a_flipped_triangle_keep_their_area() {
        let unit = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let by_edge = Mesh::cuboid([10.0, 10.0, 0.0], [20.0, 20.0, 10.0]);
        let by_face = Mesh::cuboid([10.0, 0.0, 0.0], [20.0, 10.0, 10.0]);
        for seed in 0..200 {
            for (name, other) in [("edge", &by_edge), ("face", &by_face)] {
                // Side triangles are 4..12; flip a different one each time.
                let positions = soup(&[unit.clone(), other.clone()], Some(4 + seed as usize % 8), seed);
                let cut = &slice_mesh(&positions, [0.0; 3], &[5.0])[0];
                let areas: Vec<f32> = cut.iter().map(|p| signed_area(&p.points) as f32).collect();
                // Cubes sharing a face may also come out as their 20 x 10 union.
                let ok = match name {
                    "edge" => areas.len() == 2 && areas.iter().all(|&a| approx(a, 100.0, 1e-3)),
                    _ => {
                        (areas.len() == 1 || areas.len() == 2)
                            && areas.iter().all(|&a| a > 0.0)
                            && approx(areas.iter().sum(), 200.0, 1e-3)
                    }
                };
                assert!(ok && cut.iter().all(|p| p.closed), "{name} seed {seed}: {cut:?}");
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
    fn embedded_body_with_a_flipped_triangle_stays_solid() {
        // A small block sunk into a big one, as in embossed text: one wrongly
        // wound triangle must not turn the small block into a hole.
        let big = Mesh::cuboid([0.0; 3], [20.0, 20.0, 10.0]);
        let small = Mesh::cuboid([5.0, 5.0, 0.0], [10.0, 10.0, 10.0]);
        for seed in 0..40 {
            let positions = soup(&[small.clone(), big.clone()], Some(4 + seed as usize % 8), seed);
            let cut = &slice_mesh(&positions, [0.0; 3], &[5.0])[0];
            let mut areas: Vec<f32> = cut.iter().map(|p| signed_area(&p.points) as f32).collect();
            areas.sort_by(f32::total_cmp);
            assert!(
                areas.len() == 2 && approx(areas[0], 25.0, 1e-3) && approx(areas[1], 400.0, 1e-3),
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
    fn double_sided_patch_does_not_turn_an_open_mesh_around() {
        // The open slab-and-column mesh, its missing bottoms patched with
        // faces stored in both windings: still open, still the right way out.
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
        let total = |c: &Vec<Polyline>| c.iter().map(|p| signed_area(&p.points)).sum::<f64>() as f32;
        assert!(approx(total(&cuts[0]), 10_000.0, 1e-2), "{:?}", cuts[0]);
        assert!(approx(total(&cuts[1]), 100.0, 1e-3), "{:?}", cuts[1]);
    }

    #[test]
    fn hole_keeps_its_direction_next_to_a_cracked_outer_wall() {
        let mut m = tube(10.0, 6.0, 4.0, 48);
        // Flip one inner-wall triangle (8 per side: outer 2, inner 2, ...),
        // then drop the first outer-wall triangle.
        m.positions.swap(162 * 3, 162 * 3 + 1);
        m.positions.drain(..3);
        let cut = &slice_mesh(&m.positions, [0.0; 3], &[2.0])[0];
        let hole: Vec<f64> = cut.iter().filter(|p| p.closed).map(|p| signed_area(&p.points)).collect();
        let poly = 24.0 * 36.0 * (std::f64::consts::TAU / 48.0).sin();
        assert!(hole.len() == 1 && (hole[0] + poly).abs() < 1e-3, "{cut:?}");
        assert_eq!(cut.iter().filter(|p| !p.closed).count(), 1);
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
        // Two cubes side by side, one inside out.
        let pair = [cube([0.0; 3], [10.0; 3], false), cube([20.0, 0.0, 0.0], [30.0, 10.0, 10.0], true)].concat();
        assert_eq!(areas(&slice_mesh(&pair, [0.0; 3], &[5.0])[0]), [100.0, 100.0]);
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
        // A bar whose front face is stored in both windings, in any order.
        let bar = Mesh::cuboid([0.0; 3], [100.0, 10.0, 10.0]);
        let mut extra = bar.positions[12..18].to_vec();
        extra.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(0, 1));
        let doubled = Mesh {
            positions: [bar.positions.clone(), extra].concat(),
            ..Mesh::new()
        };
        for seed in 0..20 {
            let cut = &slice_mesh(&soup(std::slice::from_ref(&doubled), None, seed), [0.0; 3], &[5.0])[0];
            assert_eq!(cut.len(), 1, "seed {seed}: {cut:?}");
            assert_eq!(areas(cut), [1000.0], "seed {seed}");
        }
        // Two cubes sharing a face, each with its own copy of it (the same
        // triangles, wound the other way): one body.
        let a = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let mut b = Mesh::cuboid([10.0, 0.0, 0.0], [20.0, 10.0, 10.0]);
        b.positions[30..36].copy_from_slice(&a.positions[24..30]); // left face := a's right face
        b.positions[30..36].as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(0, 1));
        for seed in 0..20 {
            let cut = &slice_mesh(&soup(&[a.clone(), b.clone()], None, seed), [0.0; 3], &[5.0])[0];
            assert_eq!(areas(cut), [200.0], "seed {seed}: {cut:?}");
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
        // A whole body stored twice, either way round.
        for copy in [bar.clone(), turned(&bar)] {
            assert_eq!(cut_areas(&[bar.clone(), copy].concat(), 5.0), [1000.0]);
        }
    }

    #[test]
    fn touching_bodies_one_inside_out() {
        // Each cube keeps its own copy of the face they share; the inside-out
        // one's copy then runs the same way as the other's.
        let a = grid_box([0.0; 3], [10.0; 3], 2);
        let b = grid_box([10.0, 0.0, 0.0], [20.0, 10.0, 10.0], 2);
        for (a, b) in [(turned(&a), b.clone()), (a.clone(), turned(&b))] {
            assert_eq!(cut_areas(&[a, b].concat(), 5.0), [200.0]);
        }
    }

    #[test]
    fn void_behind_a_seam() {
        // A hollow box whose outside was tessellated as two halves that meet
        // at z = 10 without sharing edges (the upper walls have more
        // vertices): neither half holds the void on its own.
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
            for z in [7.0, 13.0] {
                assert_eq!(cut_areas(&t, z), [-100.0, 400.0], "{inside_out} {z}");
            }
        }
    }

    #[test]
    fn parts_of_both_windings_on_one_plate() {
        // An inside-out hollow box next to a bigger box that is fine: the
        // hollow one is turned with its void.
        let hollow = [grid_box([0.0; 3], [20.0; 3], 1), turned(&grid_box([5.0; 3], [15.0; 3], 1))].concat();
        let big = grid_box([40.0, 0.0, 0.0], [100.0, 60.0, 20.0], 1);
        assert_eq!(cut_areas(&[turned(&hollow), big.clone()].concat(), 10.0), [-100.0, 400.0, 3600.0]);
        assert_eq!(cut_areas(&[hollow, turned(&big)].concat(), 10.0), [-100.0, 400.0, 3600.0]);
        // A block standing free in the void of a hollow box is a body of its
        // own, whichever way either was wound.
        let outer = [grid_box([0.0; 3], [30.0; 3], 1), turned(&grid_box([5.0; 3], [25.0; 3], 1))].concat();
        let block = grid_box([10.0; 3], [20.0; 3], 1);
        for (a, b) in [(false, false), (true, false), (false, true), (true, true)] {
            let outer = if a { turned(&outer) } else { outer.clone() };
            let block = if b { turned(&block) } else { block.clone() };
            assert_eq!(cut_areas(&[outer, block].concat(), 15.0), [-400.0, 100.0, 900.0], "{a} {b}");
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
        // is not welded to the plate at all.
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
            assert_eq!(cut_areas(&[plate, bore].concat(), 5.0), [-100.0, 1600.0], "{a} {b}");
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
            assert_eq!(cut_areas(&t, 15.0), [-100.0, 1600.0], "{a} {b}");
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
        t.extend(grid_box([1e5, 1e5, 0.0], [1e5 + 0.01, 1e5 + 0.01, 0.01], 1));
        let start = std::time::Instant::now();
        let a = cut_areas(&t, 55.0);
        assert!(start.elapsed().as_secs_f32() < 10.0, "{:?}", start.elapsed());
        assert_eq!(a.len(), 101);
        assert!(a[..100].iter().all(|&x| approx(x, -4.0, 1e-3)) && a[100] == 10_000.0, "{a:?}");
    }

    #[test]
    fn faces_stored_three_times() {
        let cube = grid_box([0.0; 3], [10.0; 3], 1);
        assert_eq!(cut_areas(&[cube.clone(), cube.clone(), cube.clone()].concat(), 5.0), [100.0]);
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
            assert_eq!(cut_areas(&t, 5.0), [100.0]);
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
            assert_eq!(areas(layer), [200.0]);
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
            assert_eq!(cut_areas(&[hollow, block].concat(), 10.0), [-400.0, 100.0, 900.0], "{a} {b}");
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
        for degrees in [0.0f32, 30.0, 47.3] {
            let (s, c) = degrees.to_radians().sin_cos();
            let t: Vec<[Vec3; 3]> = cube.iter().map(|t| t.map(|p| [p[0] * c - p[1] * s + 3.7, p[0] * s + p[1] * c - 1.3, p[2]])).collect();
            let cut = slice_mesh(&t.concat(), [0.0; 3], &[3.0, 6.0]);
            for layer in &cut {
                assert!(layer.len() == 1 && layer[0].closed, "{degrees}: {layer:?}");
                assert!(approx(signed_area(&layer[0].points) as f32, 100.0, 1e-2), "{degrees}: {layer:?}");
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
        assert_eq!(c[0], b[0]);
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

    #[test]
    fn retaining_intersections_preserves_public_sections_and_audit() {
        let mesh = Mesh::cuboid([0.; 3], [3., 4., 1.]);
        let planes = [0.1, 0.9, 1.5];
        let (native, audit) =
            slice_mesh_checked(&mesh.positions, [0.; 3], &planes, PlaneSide::Above);
        let full = slice_mesh_with_detail(&mesh.positions, [0.; 3], &planes, PlaneSide::Above);
        assert_eq!(native, full.layers);
        assert_eq!(audit, full.audit);
        assert_eq!(full.omitted.len(), planes.len());
        assert!(full.omitted[2].is_empty());
        for (rings, omitted) in full.layers.iter().zip(full.omitted).take(2) {
            assert_eq!(rings.len(), 1);
            let points = &rings[0].points;
            assert_eq!(points.len(), 4);
            assert_eq!(omitted[0].len(), 4);
            for (i, p) in omitted[0].iter().enumerate() {
                assert_eq!(p.before, i + 1);
                // Each original triangulation diagonal crosses one side.
                let a = points[i];
                let b = points[(i + 1) % points.len()];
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
        let planes = [0., 0.5, 1.];
        let raw = slice_mesh_with_detail(&mesh.positions, [0.; 3], &planes, PlaneSide::Above);
        let grid = slice_mesh_with_grid(
            &mesh.positions,
            [0.; 3],
            &planes,
            PlaneSide::Above,
            std::num::NonZeroU32::new(100_000).unwrap(),
        );
        assert_eq!(grid.sections.layers, raw.layers);
        assert_eq!(grid.sections.omitted, raw.omitted);
        assert_eq!(grid.sections.audit, raw.audit);
        assert!(grid.rings[2].is_empty());
        // The shifted endpoint scales to 11001. Halfway along this
        // edge, rounding only the interpolated float would give 5500.
        assert!(grid.rings[1][0].contains(&[5501, 0]));
        for (i, rings) in grid.rings.iter().enumerate() {
            for (j, ring) in rings.iter().enumerate() {
                let mut native = raw.layers[i][j].points.clone();
                for (n, p) in raw.omitted[i][j].iter().enumerate() {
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
        let scale = std::num::NonZeroU32::new(100_000).unwrap();
        let exact = crate::Aabb::new([0., -12., 0.], [2., -8., 1.]);
        assert_eq!(GridOrigin::Centered(exact).shift(scale), [99_999, -999_999]);
        for (min, max, expected) in [
            (100., 125.2, [-1_259_999, 1_260_001]),
            (-125.2, -100., [-1_260_001, 1_259_999]),
            // The centre of the translated float mesh crosses a grid line.
            (100.1, 125.2, [-1_255_000, 1_255_000]),
        ] {
            let bounds = crate::Aabb::new([min, -2., 0.], [max, 2., 1.]);
            let mesh = Mesh::cuboid(bounds.min, bounds.max);
            let origin = GridOrigin::Centered(bounds);
            let result = slice_mesh_in_frame(
                &mesh.positions,
                [0.; 3],
                &[0.5],
                PlaneSide::Above,
                scale,
                origin,
                None,
            );
            let shift = origin.shift(scale);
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
        let scale = std::num::NonZeroU32::new(100_000).unwrap();
        let side = PlaneSide::Above;
        let base = slice_mesh_with_grid(&mesh.positions, [0.; 3], &planes, side, scale);
        let offset = [32_768. + 0.375, -131_072. - 0.125, 0.];
        let mut shifted = slice_mesh_with_grid_at(
            &mesh.positions,
            offset,
            &planes,
            side,
            scale,
            [offset[0], offset[1]],
        );
        let native = slice_mesh_with_detail(&mesh.positions, offset, &planes, side);
        assert_eq!(shifted.sections.layers, native.layers);
        assert_eq!(shifted.sections.omitted, native.omitted);
        assert_eq!(shifted.sections.audit, native.audit);
        for p in shifted.rings.iter_mut().flatten().flatten() {
            p[0] -= 3_276_837_500;
            p[1] += 13_107_212_500;
        }
        assert_eq!(shifted.rings, base.rings);
    }

    #[test]
    fn simplify_keeps_corners_and_spikes() {
        let square = vec![[0.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 5.0]];
        let s = simplify(square, true).unwrap();
        assert_eq!(s.len(), 4);
        // Open polyline: endpoints stay, middle collinear point goes.
        let open = simplify(vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], false).unwrap();
        assert_eq!(open, vec![[0.0, 0.0], [2.0, 0.0]]);
        // A back-and-forth spike is not "collinear between neighbours".
        let spike = simplify(vec![[0.0, 0.0], [10.0, 0.0], [5.0, 0.0], [5.0, 5.0]], true).unwrap();
        assert!(spike.contains(&[10.0, 0.0]));
        assert!(simplify(vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], true).is_none());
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
