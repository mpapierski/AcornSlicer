//! A hardware viewport inside a GPUI window.
//!
//! GPUI 0.3 composites platform views ([`gpui::NativeView`]) beneath its own
//! content. We attach an empty `NSView`, let wgpu put a `CAMetalLayer` on it,
//! and present swapchain images straight to that layer: the GPU renders the
//! scene and the window server composites it. No pixels are read back or
//! uploaded through GPUI's image atlas.

use gpui::{App, Bounds, NativeView, Pixels, Window};
use std::ptr::NonNull;
use viewport::{Gpu, OrbitCamera, Picture, PreviewBuffers, Renderer, SceneView, wgpu};

/// Size in device pixels plus the scene revision last presented.
type Presented = (u32, u32, u64);

pub struct GpuViewport {
    // Field order matters: the surface must drop before the view it draws into.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    gpu: Gpu,
    presented: Option<Presented>,
    native_view: NativeView,
    #[allow(dead_code)]
    ns_view: objc2::rc::Retained<objc2::runtime::AnyObject>,
}

impl GpuViewport {
    pub fn new(window: &mut Window, cx: &mut App) -> Result<Self, String> {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        use raw_window_handle::{
            AppKitDisplayHandle, AppKitWindowHandle, RawDisplayHandle, RawWindowHandle,
        };

        // SAFETY: plain NSView construction on the main thread (GPUI opens
        // windows on the main thread).
        let ns_view: Retained<AnyObject> = unsafe {
            let view: Retained<AnyObject> = msg_send![class!(NSView), new];
            let _: () = msg_send![&*view, setWantsLayer: true];
            view
        };
        let view_ptr = NonNull::from(&*ns_view).cast();

        // SAFETY: the view is live, not in any hierarchy yet, and we leave its
        // frame and visibility to GPUI.
        let native_view = unsafe { NativeView::new(view_ptr, window, cx) }
            .map_err(|e| format!("cannot embed a native view: {e}"))?;
        native_view.set_background(clear_hsla(), cx);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        // SAFETY: `ns_view` is retained by this struct (and by GPUI) for at
        // least as long as the surface, which is declared first and so drops first.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::AppKit(AppKitDisplayHandle::new())),
                raw_window_handle: RawWindowHandle::AppKit(AppKitWindowHandle::new(view_ptr)),
            })
        }
        .map_err(|e| format!("cannot create a Metal surface: {e}"))?;

        let gpu = Gpu::new(instance, Some(&surface)).map_err(|e| e.to_string())?;
        // wgpu panics on errors nobody handles; a frame that fails should
        // not take the app down with it.
        gpu.device.on_uncaptured_error(std::sync::Arc::new(|e| eprintln!("GPU error: {e}")));
        let caps = surface.get_capabilities(&gpu.adapter);
        // A non-sRGB format matches GPUI's own BGRA8 output, so colours agree
        // with the surrounding UI.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let mut config = surface
            .get_default_config(&gpu.adapter, 1, 1)
            .ok_or("surface is not supported by the adapter")?;
        config.format = format;
        config.present_mode = wgpu::PresentMode::Fifo;
        config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
        config.desired_maximum_frame_latency = 1;

        let renderer = Renderer::new(&gpu.device, format, 4);
        Ok(Self {
            surface,
            config,
            renderer,
            gpu,
            presented: None,
            native_view,
            ns_view,
        })
    }

    pub fn native_view(&self) -> NativeView {
        self.native_view.clone()
    }

    pub fn adapter_name(&self) -> String {
        let info = self.gpu.adapter.get_info();
        format!("{} ({:?})", info.name, info.backend)
    }

    /// The device, for uploading previews from a worker thread.
    pub fn device(&self) -> wgpu::Device {
        self.gpu.device.clone()
    }

    /// Shows paths uploaded with [`viewport::PathCache::upload`], handing
    /// back the ones they replace, to be freed off the main thread.
    #[must_use]
    pub fn set_preview(&mut self, buffers: PreviewBuffers, generation: u64) -> Option<PreviewBuffers> {
        self.presented = None;
        self.renderer.set_preview(buffers, generation)
    }

    /// Stops showing the slices, handing back their GPU copy, to be freed
    /// off the main thread.
    #[must_use]
    pub fn clear_preview(&mut self) -> Option<PreviewBuffers> {
        self.presented = None;
        self.renderer.clear_preview()
    }

    /// Keeps the result of a stage for `ViewMode::Picture`, handing back the one that it
    /// replaces, to be freed off the main thread.
    #[must_use]
    pub fn set_picture(&mut self, picture: Option<Picture>) -> Option<Picture> {
        self.presented = None;
        self.renderer.set_picture(picture)
    }

    /// Renders and presents if the size or the scene revision changed since
    /// the last presented frame; returns whether it did.
    pub fn draw(
        &mut self,
        bounds: Bounds<Pixels>,
        scale_factor: f32,
        revision: u64,
        camera: &OrbitCamera,
        scene: SceneView<'_>,
    ) -> bool {
        // Beyond the biggest texture the device makes, the image is
        // stretched rather than lost.
        let max = self.gpu.device.limits().max_texture_dimension_2d.max(1);
        let width = ((f32::from(bounds.size.width) * scale_factor).round().max(1.0) as u32).min(max);
        let height = ((f32::from(bounds.size.height) * scale_factor).round().max(1.0) as u32).min(max);
        if self.presented == Some((width, height, revision)) {
            return false;
        }
        if (self.config.width, self.config.height) != (width, height) {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.gpu.device, &self.config);
                return false;
            }
            _ => return false,
        };
        let view = frame.texture.create_view(&Default::default());
        self.renderer
            .render(&self.gpu.device, &self.gpu.queue, &view, (width, height), camera, scene);
        self.gpu.queue.present(frame);
        self.presented = Some((width, height, revision));
        true
    }

    /// Frees GPU memory the device no longer needs: finished frames, and
    /// staging copies of previews that were thrown away. Without shared
    /// memory, a preview uploaded on a worker is only staged; submitting
    /// sends the copies on their way.
    ///
    /// Only what the GPU has finished with goes, so this returns whether it
    /// has finished with everything; if not, call again a little later.
    /// Never waits: waiting would hold a lock that presenting also takes.
    pub fn reclaim(&self) -> bool {
        if !self.gpu.device.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS) {
            self.gpu.queue.submit([]);
        }
        match self.gpu.device.poll(wgpu::PollType::Poll) {
            Ok(status) => status.is_queue_empty(),
            Err(_) => true, // lost: nothing more will finish
        }
    }
}

fn clear_hsla() -> gpui::Hsla {
    let [r, g, b] = viewport::CLEAR_COLOR;
    gpui::Rgba { r, g, b, a: 1.0 }.into()
}
