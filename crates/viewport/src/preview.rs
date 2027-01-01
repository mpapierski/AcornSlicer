//! Strokes of a print in buffers of the GPU.

use crate::paths::{Motion, PathPart};
use bytemuck::Pod;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// A preview in GPU buffers, for [`crate::Renderer::set_preview`]. Any thread
/// can make it while another renders, see [`crate::PathCache::upload`].
pub struct PreviewBuffers {
    pub(crate) motion: Option<Motion>,
    pub(crate) parts: Vec<PathPart>,
    pub(crate) layers: usize,
    pub(crate) dropped: usize,
}

impl PreviewBuffers {
    pub fn move_count(&self) -> usize {
        self.motion.as_ref().map_or(0, |m| m.count as usize)
    }

    /// Layers included, counted from the bottom.
    pub fn layer_count(&self) -> usize {
        self.layers
    }

    /// Top layers left out because they did not fit in the budget.
    pub fn dropped_layers(&self) -> usize {
        self.dropped
    }
}

/// Vertices split over buffers of [`VertexChunks::BYTES`] or less: wgpu clears
/// a new buffer while holding a lock that presenting a frame also takes, so a
/// single big one would hold up the frame being drawn meanwhile.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
