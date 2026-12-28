//! Plate viewport: an orbit camera and wgpu render pipelines.
//!
//! The crate knows nothing about windows or UI toolkits. A host hands the
//! [`Renderer`] any `wgpu::TextureView` (a swapchain image, an offscreen
//! texture) and it draws the bed and the plate's objects into it.

mod camera;
mod gpu;
mod paths;
mod picture;
mod preview;
mod renderer;

pub use camera::OrbitCamera;
pub use gpu::{Gpu, GpuError, render_offscreen};
pub use paths::{ColorMode, Feature, Inspection, PathCache};
pub use picture::Picture;
pub use preview::{PreviewBuffers, PreviewMesh, build_preview, preview_vertex_budget};
pub use renderer::{CLEAR_COLOR, DEPTH_FORMAT, PreviewView, Renderer, SceneView, ViewMode};

pub use glam;
pub use wgpu;
