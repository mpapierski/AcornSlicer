//! CPU-side geometry for the slice preview: every contour edge becomes a thin
//! vertical wall one layer tall, and each layer's outline is kept as lines so
//! the current layer can be traced on top.

use crate::renderer::{FlatVertex, palette};
use bytemuck::{Pod, Zeroable};
use mesh::SlicedPlate;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// 20-byte wall vertex.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub(crate) struct LayerVertex {
    pub position: [f32; 3],
    /// xyz: outward normal. w: 0 at the layer's bottom, 127 at its top.
    pub normal: [i8; 4],
    pub color: [u8; 4],
}

/// Walls and outlines for all layers, with per-layer end offsets so any
/// prefix of layers can be drawn with one draw call.
///
/// Built on the CPU (plain data, so any thread will do), then turned into
/// [`PreviewBuffers`] with [`PreviewMesh::upload`].
#[derive(Default)]
pub struct PreviewMesh {
    pub(crate) walls: Vec<LayerVertex>,
    pub(crate) lines: Vec<FlatVertex>,
    pub(crate) ranges: LayerRanges,
}

/// Where each layer's vertices are in the wall and outline buffers.
#[derive(Clone, Default)]
pub(crate) struct LayerRanges {
    /// `walls[..wall_end[i]]` holds layers `0..=i`.
    pub wall_end: Vec<u32>,
    /// `lines[line_range(i)]` is layer `i`'s outline.
    pub line_end: Vec<u32>,
    /// Layers that did not fit in the vertex budget and were left out.
    pub dropped_layers: usize,
}

impl LayerRanges {
    pub fn wall_range(&self, layer: usize) -> Range<u32> {
        let start = if layer == 0 { 0 } else { self.wall_end[layer - 1] };
        start..self.wall_end[layer]
    }

    pub fn line_range(&self, layer: usize) -> Range<u32> {
        let start = if layer == 0 { 0 } else { self.line_end[layer - 1] };
        start..self.line_end[layer]
    }

    pub fn layer_count(&self) -> usize {
        self.wall_end.len()
    }
}

impl PreviewMesh {
    /// Layers included, counted from the bottom.
    pub fn layer_count(&self) -> usize {
        self.ranges.layer_count()
    }

    /// Top layers left out because they did not fit in the vertex budget.
    pub fn dropped_layers(&self) -> usize {
        self.ranges.dropped_layers
    }

    /// CPU memory held by the vertices, in bytes.
    pub fn byte_size(&self) -> usize {
        self.walls.len() * size_of::<LayerVertex>() + self.lines.len() * size_of::<FlatVertex>()
    }
}

impl PreviewMesh {
    /// Copies the vertices into GPU buffers on `device`, freeing the CPU
    /// copy. It submits nothing, so any thread can do it while another
    /// renders.
    ///
    /// Where the device was created with `MAPPABLE_PRIMARY_BUFFERS` (shared
    /// memory, see [`crate::Gpu::new`]) the vertices are written straight
    /// into the buffers. Otherwise wgpu stages them, and the copies go out
    /// with the next submission on the device.
    ///
    /// The vertices go in buffers of a few MiB each: wgpu clears a new
    /// buffer while holding a lock that presenting a frame also takes, so a
    /// single big one would hold up the frame being drawn meanwhile.
    pub fn upload(self, device: &wgpu::Device) -> PreviewBuffers {
        self.upload_with(device, &AtomicBool::new(false)).unwrap()
    }

    /// [`Self::upload`], stopping between buffers once `cancel` is set
    /// (then `None`).
    pub fn upload_with(self, device: &wgpu::Device, cancel: &AtomicBool) -> Option<PreviewBuffers> {
        let PreviewMesh { walls, lines, ranges } = self;
        Some(PreviewBuffers {
            paths: None,
            walls: VertexChunks::upload(device, "layer walls", &walls, cancel)?,
            lines: VertexChunks::upload(device, "layer outlines", &lines, cancel)?,
            ranges,
        })
    }
}

/// Vertices split over buffers of [`VertexChunks::BYTES`] or less.
#[derive(Default)]
pub(crate) struct VertexChunks {
    buffers: Vec<wgpu::Buffer>,
    /// Vertices in each buffer but the last.
    per: u32,
}

impl VertexChunks {
    /// Most bytes in one buffer.
    const BYTES: usize = 8 << 20;

    /// `None` once `cancel` is set.
    pub(crate) fn upload<T: Pod>(
        device: &wgpu::Device,
        label: &str,
        vertices: &[T],
        cancel: &AtomicBool,
    ) -> Option<Self> {
        // A multiple of 6, so no triangle or line is split between buffers.
        let per = (Self::BYTES / size_of::<T>() / 6 * 6).max(6);
        Self::upload_chunks(device, label, vertices, per, cancel)
    }

    /// Aligned instance streams must split at exactly the same indices.
    pub(crate) fn upload_aligned<T: Pod>(
        &self,
        device: &wgpu::Device,
        label: &str,
        vertices: &[T],
        cancel: &AtomicBool,
    ) -> Option<Self> {
        Self::upload_chunks(device, label, vertices, self.per as usize, cancel)
    }

    fn upload_chunks<T: Pod>(
        device: &wgpu::Device,
        label: &str,
        vertices: &[T],
        per: usize,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        debug_assert!(per * size_of::<T>() <= Self::BYTES);
        let mut buffers = Vec::with_capacity(vertices.len().div_ceil(per));
        for chunk in vertices.chunks(per) {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            buffers.push(vertex_buffer(device, label, bytemuck::cast_slice(chunk)));
        }
        Some(Self { buffers, per: per as u32 })
    }

    pub fn is_empty(&self) -> bool {
        self.buffers.is_empty()
    }

    /// The buffers holding the vertices in `range`, each with the part of
    /// the range it holds, counted from its own start.
    pub fn parts(&self, range: Range<u32>) -> impl Iterator<Item = (&wgpu::Buffer, Range<u32>)> {
        split(self.per, self.buffers.len(), range).map(|(i, r)| (&self.buffers[i], r))
    }
}

/// A vertex buffer holding `bytes`. Where the device shares memory with
/// the CPU (`MAPPABLE_PRIMARY_BUFFERS`) the bytes are written straight in;
/// otherwise wgpu stages them, and the copy goes out with the next
/// submission on the device. Unlike `create_buffer_init` this never panics:
/// on a lost device the buffer stays empty, and nothing is drawn anyway.
pub(crate) fn vertex_buffer(device: &wgpu::Device, label: &str, bytes: &[u8]) -> wgpu::Buffer {
    let direct = device.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
    let usage = if direct {
        wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::MAP_WRITE
    } else {
        wgpu::BufferUsages::VERTEX
    };
    let size = (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT).max(wgpu::COPY_BUFFER_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: true,
    });
    if let Ok(mut range) = buffer.get_mapped_range_mut(..) {
        range.slice(..bytes.len()).copy_from_slice(bytes);
    }
    buffer.unmap();
    buffer
}

/// `range` cut where buffers of `per` vertices meet, among `count` buffers:
/// (buffer, the part in it counted from its start).
fn split(per: u32, count: usize, range: Range<u32>) -> impl Iterator<Item = (usize, Range<u32>)> {
    let per = per.max(1);
    let first = (range.start / per) as usize;
    (first..count).map_while(move |i| {
        let base = i as u32 * per;
        (base < range.end).then(|| (i, range.start.max(base) - base..range.end.min(base + per) - base))
    })
}

/// A preview in GPU buffers, for [`crate::Renderer::set_preview`].
#[derive(Default)]
pub struct PreviewBuffers {
    pub(crate) paths: Option<crate::paths::Paths>,
    pub(crate) walls: VertexChunks,
    pub(crate) lines: VertexChunks,
    pub(crate) ranges: LayerRanges,
}

impl PreviewBuffers {
    pub fn move_count(&self) -> usize {
        self.paths.as_ref().and_then(|p| p.motion.as_ref()).map_or(0, |m| m.count as usize)
    }

    /// Layers included, counted from the bottom.
    pub fn layer_count(&self) -> usize {
        self.paths
            .as_ref()
            .map_or_else(|| self.ranges.layer_count(), |paths| paths.layers)
    }

    /// Top layers left out because they did not fit in the vertex budget.
    pub fn dropped_layers(&self) -> usize {
        self.paths
            .as_ref()
            .map_or(self.ranges.dropped_layers, |paths| paths.dropped)
    }
}

/// Wall vertices per contour segment (two triangles).
const WALL_VERTICES: usize = 6;

/// The most wall vertices a preview may hold, for [`build_preview`]'s
/// `max_vertices`: 1 GiB of them (about 1.5 GiB with the outlines).
pub fn preview_vertex_budget() -> usize {
    (1 << 30) / size_of::<LayerVertex>()
}

/// Builds the preview, leaving out the layers from the first one that would
/// push the wall buffer past `max_vertices`.
pub fn build_preview(sliced: &SlicedPlate, max_vertices: usize) -> PreviewMesh {
    // Count first so the vectors are allocated once, at their final size.
    let mut kept = 0;
    let mut segments = 0usize;
    for layer in &sliced.layers {
        let n: usize = layer.contours.iter().map(|c| c.segment_count()).sum();
        if (segments + n) * WALL_VERTICES > max_vertices {
            break;
        }
        segments += n;
        kept += 1;
    }
    let mut out = PreviewMesh {
        walls: Vec::with_capacity(segments * WALL_VERTICES),
        lines: Vec::with_capacity(segments * 2),
        ranges: LayerRanges {
            wall_end: Vec::with_capacity(kept),
            line_end: Vec::with_capacity(kept),
            dropped_layers: sliced.layers.len() - kept,
        },
    };
    for layer in &sliced.layers[..kept] {
        let (z0, z1) = (layer.span.bottom, layer.span.top);
        // Lift outlines a hair above the wall tops so they win the depth test.
        let zl = z1 + 0.01;
        for contour in &layer.contours {
            let [r, g, b, _] = palette(contour.object);
            let color = [r, g, b].map(|c| (c * 255.0).round() as u8);
            let color = [color[0], color[1], color[2], 255];
            let n = contour.points.len();
            let edges = contour.segment_count();
            for i in 0..edges {
                let p = contour.points[i];
                let q = contour.points[(i + 1) % n];
                let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                let len = (dx * dx + dy * dy).sqrt();
                if len < 1e-9 {
                    continue;
                }
                // Outer loops run counter-clockwise, so outward is to the right.
                let nx = (dy / len * 127.0).round() as i8;
                let ny = (-dx / len * 127.0).round() as i8;
                let v = |x: f32, y: f32, z: f32, top: bool| LayerVertex {
                    position: [x, y, z],
                    normal: [nx, ny, 0, if top { 127 } else { 0 }],
                    color,
                };
                let (a, b, c, d) = (
                    v(p[0], p[1], z0, false),
                    v(q[0], q[1], z0, false),
                    v(q[0], q[1], z1, true),
                    v(p[0], p[1], z1, true),
                );
                out.walls.extend_from_slice(&[a, b, c, a, c, d]);
                let lc = [1.0, 0.7, 0.25, 1.0];
                out.lines.push(FlatVertex {
                    position: [p[0], p[1], zl],
                    color: lc,
                });
                out.lines.push(FlatVertex {
                    position: [q[0], q[1], zl],
                    color: lc,
                });
            }
        }
        out.ranges.wall_end.push(out.walls.len() as u32);
        out.ranges.line_end.push(out.lines.len() as u32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate, SliceSettings, slice_plate};

    #[test]
    fn ranges_are_cut_where_buffers_meet() {
        let parts = |r| split(6, 3, r).collect::<Vec<_>>();
        assert_eq!(parts(0..0), vec![]);
        assert_eq!(parts(0..6), vec![(0, 0..6)]);
        assert_eq!(parts(2..4), vec![(0, 2..4)]);
        assert_eq!(parts(4..14), vec![(0, 4..6), (1, 0..6), (2, 0..2)]);
        assert_eq!(parts(6..12), vec![(1, 0..6)]);
        assert_eq!(parts(12..18), vec![(2, 0..6)]);
        // Past the last buffer: nothing more.
        assert_eq!(parts(16..30), vec![(2, 4..6)]);
        assert_eq!(parts(18..30), vec![]);
    }

    #[test]
    fn cube_preview_ranges() {
        let mut plate = Plate::new([100.0, 100.0]);
        plate.add("cube", Mesh::cuboid([0.0; 3], [10.0; 3]));
        let sliced = slice_plate(&plate, &SliceSettings::default());
        let p = build_preview(&sliced, usize::MAX);
        assert_eq!(p.layer_count(), 50);
        // 4 edges per square layer, 6 vertices per wall quad, 2 per line.
        assert_eq!(p.ranges.wall_range(0), 0..24);
        assert_eq!(p.ranges.wall_range(49), 49 * 24..50 * 24);
        assert_eq!(p.ranges.line_range(3), 24..32);
        assert_eq!(p.walls.len(), 50 * 24);
        assert_eq!(p.walls.capacity(), p.walls.len());
        // Walls face outward: the wall on the +X side has +X normal.
        let max_x = p.walls.iter().map(|v| v.position[0]).fold(f32::MIN, f32::max);
        for v in p.walls.iter().filter(|v| v.position[0] == max_x && v.normal[1] == 0) {
            assert_eq!(v.normal[0], 127);
        }
        assert_eq!(p.dropped_layers(), 0);
    }

    #[test]
    fn vertex_budget_drops_whole_layers() {
        let mut plate = Plate::new([100.0, 100.0]);
        plate.add("cube", Mesh::cuboid([0.0; 3], [10.0; 3]));
        let sliced = slice_plate(&plate, &SliceSettings::default());
        let p = build_preview(&sliced, 24 * 10 + 5);
        assert_eq!(p.layer_count(), 10);
        assert_eq!(p.dropped_layers(), 40);
        assert_eq!(p.walls.len(), 240);
        assert_eq!(p.ranges.line_end.len(), 10);
        assert!(build_preview(&sliced, 0).layer_count() == 0);
    }
}
