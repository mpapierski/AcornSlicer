//! Experimental slicer front end.

mod export;
#[cfg(target_os = "macos")]
mod gpu_view;
mod inspector;
mod options;
mod picture;
mod playback;
mod presets;
mod widgets;

use gpui::{
    App, Bounds, Context, DispatchPhase, Div, ExternalPaths, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, PinchEvent,
    Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Task, TouchPhase, Window, WindowBounds,
    WindowOptions, canvas, div, prelude::*, px, relative, rgb, size,
};
use gpui_platform::application;
use mesh::{ObjectId, Plate};
use options::{OptionEditor, OptionGroup, OptionKey, PrintOptions};
use slicer::{Overrides, Report};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewport::{
    Inspection, OrbitCamera, PathCache, PreviewBuffers, PreviewView, SceneView, ViewMode, wgpu,
};
use widgets::*;

#[cfg(target_os = "macos")]
use gpu_view::GpuViewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Add, arrange and inspect models.
    Prepare,
    /// Look at the sliced layers.
    Preview,
}

/// Sidebar widths, in logical pixels.
const SIDEBAR_DEFAULT: f32 = 330.0;
const SIDEBAR_MIN: f32 = 240.0;
const SIDEBAR_MAX: f32 = 640.0;

/// Tabs of the Process section.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcessTab {
    Quality,
    Strength,
    Speed,
    Support,
    Planning,
    Job,
}

impl ProcessTab {
    const ALL: [ProcessTab; 6] = [
        ProcessTab::Quality,
        ProcessTab::Strength,
        ProcessTab::Speed,
        ProcessTab::Support,
        ProcessTab::Planning,
        ProcessTab::Job,
    ];

    fn title(self) -> &'static str {
        match self {
            ProcessTab::Quality => "Quality",
            ProcessTab::Strength => "Strength",
            ProcessTab::Speed => "Speed",
            ProcessTab::Support => "Support",
            ProcessTab::Planning => "Planning",
            ProcessTab::Job => "Job",
        }
    }
}

/// A settings field being typed into.
struct Editing {
    object: Option<ObjectId>,
    key: OptionKey,
    text: String,
    /// Not typed into yet: the first character replaces the old value.
    fresh: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    button: MouseButton,
    last: Point<Pixels>,
    travelled: f32,
}

/// Only a publication guard for the UI. Computation keys live in the engine.
type SliceKey = u64;

#[derive(Default)]
struct Slices {
    error: Option<String>,
    /// The slices Preview shows. While re-slicing after an edit in Preview
    /// this is the previous, stale result.
    result: Option<Arc<Report>>,
    profiles: Option<(profiles::Job, Arc<profiles::Resolved>)>,
    /// What the inspector says about the preview before this one. None while `comparing` still
    /// works it out.
    previous: Option<inspector::Previous>,
    comparing: Option<Task<()>>,
    /// Key of `result`.
    key: Option<SliceKey>,
    /// Bumped with every new `result`; the GPU copy is tagged with it.
    generation: u64,
    file: Option<Arc<plate_archive::LocalGcode>>,
    exporting: bool,
    export_note: Option<Result<String, String>>,
    /// Layers of `result` the GPU preview holds; any above did not fit.
    shown_layers: usize,
    /// Key being computed by `task`, if any.
    running: Option<SliceKey>,
    task: Option<Task<()>>,
    /// Superseded jobs finish the active stage and skip remaining work.
    cancel: Option<Arc<AtomicBool>>,
    elapsed: Duration,
    /// Height that was on screen when stale slices were freed, to come back
    /// to when Preview slices again.
    anchor_z: Option<f32>,
}

/// What a background slicing job hands back.
struct SliceJob {
    sliced: Report,
    file: Option<Arc<plate_archive::LocalGcode>>,
    /// The preview, already in GPU buffers (none without a GPU).
    buffers: Option<PreviewBuffers>,
    /// Layers the preview holds.
    shown_layers: usize,
    elapsed: Duration,
}

/// Uploads on the calling (worker) thread, inside an autorelease pool since
/// worker threads have none of their own.
/// `None` once `cancel` is set.
fn upload_preview(
    cache: &PathCache,
    report: &Report,
    device: &wgpu::Device,
    cancel: &AtomicBool,
) -> Option<PreviewBuffers> {
    let upload = || cache.upload(report, device, 1 << 30, cancel);
    #[cfg(target_os = "macos")]
    return objc2::rc::autoreleasepool(|_| upload());
    #[cfg(not(target_os = "macos"))]
    upload()
}

/// Wait this long after an edit before re-slicing, so a burst of clicks on
/// a stepper starts one job rather than one per click.
const RESLICE_DELAY: Duration = Duration::from_millis(120);

struct Slicer {
    plate: Plate,
    options: PrintOptions,
    profiles: presets::Profiles,
    selected: Option<ObjectId>,
    mode: Mode,
    camera: OrbitCamera,
    /// Bumped whenever anything that affects the viewport image changes.
    revision: u64,
    /// Guards publication when the plate or its effective settings change.
    plate_revision: u64,
    slices: Slices,
    /// Highest layer shown in Preview.
    top_layer: usize,
    drag: Option<Drag>,
    slider_dragging: bool,
    /// Cursor offset from the thumb's centre when the thumb was grabbed.
    slider_grab: Pixels,
    /// Scroll over the slider not yet turned into whole layers.
    slider_scroll: f32,
    slider_bounds: Bounds<Pixels>,
    /// Side panel state.
    sidebar_visible: bool,
    sidebar_width: f32,
    /// The sidebar's edge is being dragged.
    sidebar_resizing: bool,
    printer_open: bool,
    profile_open: bool,
    process_open: bool,
    process_tab: ProcessTab,
    /// Process shows the plate's objects instead of the global settings.
    process_objects: bool,
    editing: Option<Editing>,
    /// Scroll over a settings field not yet turned into whole steps.
    field_scroll: f32,
    slicer: slicer::Slicer,
    path_cache: PathCache,
    overrides: HashMap<ObjectId, Overrides>,
    pipeline_open: bool,
    summary_scroll: gpui::ScrollHandle,
    inspection: Option<inspector::Selection>,
    route_index: Option<usize>,
    procedure_view: inspector::ProcedureView,
    graph_object: Option<ObjectId>,
    warning_index: usize,
    playback: playback::Playback,
    pictures: picture::Pictures,
    code_inspector: inspector::CodeInspector,
    viewport_bounds: Bounds<Pixels>,
    focus: FocusHandle,
    #[cfg(target_os = "macos")]
    gpu: Option<GpuViewport>,
    /// Polls the GPU until it has finished with all it was sent; see
    /// [`Self::reclaim_gpu`].
    settling: Option<Task<()>>,
    status: SharedString,
}

impl Slicer {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profiles = presets::Profiles::default();
        let options = profiles.resolved.options;
        Self::load_profiles(cx);
        let plate = Plate::new(options.bed_size);
        let camera = OrbitCamera::for_bed(plate.bed_size);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        #[cfg(target_os = "macos")]
        let (gpu, status) = match GpuViewport::new(window, cx) {
            Ok(gpu) => {
                let status = format!("GPU: {}", gpu.adapter_name());
                (Some(gpu), status)
            }
            Err(e) => (None, format!("Viewport unavailable: {e}")),
        };
        #[cfg(not(target_os = "macos"))]
        let status = "The hardware viewport is only wired up on macOS so far".to_string();

        Self {
            plate,
            options,
            profiles,
            selected: None,
            mode: Mode::Prepare,
            camera,
            revision: 0,
            plate_revision: 0,
            slices: Slices::default(),
            top_layer: 0,
            drag: None,
            slider_dragging: false,
            slider_grab: px(0.),
            slider_scroll: 0.0,
            slider_bounds: Bounds::default(),
            sidebar_visible: true,
            sidebar_width: SIDEBAR_DEFAULT,
            sidebar_resizing: false,
            printer_open: true,
            profile_open: false,
            process_open: true,
            process_tab: ProcessTab::Strength,
            process_objects: false,
            editing: None,
            field_scroll: 0.0,
            slicer: slicer::Slicer::default(),
            path_cache: PathCache::default(),
            overrides: HashMap::new(),
            pipeline_open: true,
            summary_scroll: gpui::ScrollHandle::new(),
            inspection: None,
            route_index: None,
            procedure_view: Default::default(),
            graph_object: None,
            warning_index: 0,
            playback: playback::Playback::default(),
            pictures: picture::Pictures::default(),
            code_inspector: inspector::CodeInspector::default(),
            viewport_bounds: Bounds::default(),
            focus,
            #[cfg(target_os = "macos")]
            gpu,
            settling: None,
            status: status.into(),
        }
    }

    /// Something visible changed: redraw.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_picture(cx);
        self.revision += 1;
        cx.notify();
    }

    /// The plate's contents changed: redraw and, in Preview, re-slice.
    fn plate_changed(&mut self, cx: &mut Context<Self>) {
        self.slices.export_note = None;
        self.plate_revision += 1;
        self.changed(cx);
        self.ensure_sliced(cx);
    }

    // ---- modes and slicing ----------------------------------------------

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        self.profiles.close();
        if self.mode != mode {
            self.mode = mode;
            self.changed(cx);
            self.ensure_sliced(cx);
        }
    }

    fn slice_key(&self) -> SliceKey {
        self.plate_revision
    }

    fn slices_current(&self) -> bool {
        self.slices.key == Some(self.slice_key())
    }

    /// Keeps the slices in step with the plate and settings. In Preview,
    /// starts slicing on a background thread unless the current result or
    /// the running job already matches; in Prepare, frees stale slices.
    fn ensure_sliced(&mut self, cx: &mut Context<Self>) {
        let key = self.slice_key();
        let mut replaced = false;
        if self.slices.running.is_some_and(|running| running != key) {
            // A newer revision has replaced this request.
            self.cancel_job();
            replaced = true;
            cx.notify();
        }
        if self.slices.key == Some(key) || self.slices.running == Some(key) {
            return;
        }
        if self.mode == Mode::Preview {
            self.start_slicing(key, replaced, cx);
        } else if self.slices.result.is_some() {
            // Stale and off screen: Preview slices again when it opens.
            self.drop_slices(cx);
        }
    }

    /// `replaced`: this job takes over from one just cancelled.
    fn start_slicing(&mut self, key: SliceKey, replaced: bool, cx: &mut Context<Self>) {
        let plate = self.plate.clone();
        let options = self.options;
        let registry = self.profiles.registry.clone();
        let profile_job = self.profiles.job.clone();
        let overrides = self.overrides.clone();
        let slicer = self.slicer.clone();
        let cache = self.path_cache.clone();
        self.slices.error = None;
        #[cfg(target_os = "macos")]
        let device = self.gpu.as_ref().map(GpuViewport::device);
        #[cfg(not(target_os = "macos"))]
        let device: Option<wgpu::Device> = None;
        let cancel = Arc::new(AtomicBool::new(false));
        // Wait out a burst of edits: after the first result, or when this job
        // replaces one that was still running.
        let delay = if self.slices.result.is_some() || replaced {
            RESLICE_DELAY
        } else {
            Duration::ZERO
        };
        self.slices.running = Some(key);
        self.slices.cancel = Some(cancel.clone());
        // A cancelled job is left to run out (see `cancel_job`): one that has
        // not started yet never does, and one that has stops at its next
        // cancel check.
        self.slices.task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let job = cx.background_executor().spawn(async move {
                let started = Instant::now();
                let preview = plate_archive::slice_preview(
                    &slicer,
                    &registry,
                    &profile_job,
                    &plate,
                    Some(options),
                    &overrides,
                    &cancel,
                )?;
                let sliced = preview.report;
                let file = preview.file.ok().map(Arc::new);
                let elapsed = started.elapsed();
                if cancel.load(Ordering::Relaxed) {
                    return Err("Request superseded".to_owned());
                }
                let buffers = device
                    .as_ref()
                    .map(|device| {
                        upload_preview(&cache, &sliced, device, &cancel)
                            .ok_or_else(|| "Preview upload cancelled".to_owned())
                    })
                    .transpose()?;
                let shown_layers = buffers
                    .as_ref()
                    .map_or(sliced.layers.len(), PreviewBuffers::layer_count);
                Ok::<_, String>(SliceJob {
                    sliced,
                    file,
                    buffers,
                    shown_layers,
                    elapsed,
                })
            });
            let job = job.await;
            let _ = this.update(cx, |this, cx| match job {
                Ok(job) => this.finish_slicing(key, job, cx),
                Err(message) => {
                    if this.slices.running == Some(key) {
                        this.cancel_job();
                        this.slices.error = Some(message);
                        cx.notify();
                    }
                    this.reclaim_gpu(cx);
                }
            });
        }));
        cx.notify();
    }

    fn cancel_job(&mut self) {
        if let Some(cancel) = self.slices.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        // Left to finish rather than dropped, so that whatever the job
        // uploaded comes back here to be freed: dropping the task would drop
        // it on the worker, where nothing reclaims the memory.
        if let Some(task) = self.slices.task.take() {
            task.detach();
        }
        self.slices.running = None;
    }

    /// Height of the top layer on screen, unless that is the very top.
    fn viewed_z(&self) -> Option<f32> {
        let r = self.slices.result.as_ref()?;
        (self.top_layer + 1 < self.slices.shown_layers).then(|| r.layers[self.top_layer].span.top)
    }

    /// Frees GPU memory held for frames already shown and previews thrown
    /// away. What the GPU is still busy with is freed by polling again every
    /// so often until it is done, so the memory comes back while the app
    /// sits idle too.
    fn reclaim_gpu(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            let idle = self.gpu.as_ref().is_none_or(GpuViewport::reclaim);
            if idle || self.settling.is_some() {
                return;
            }
            self.settling = Some(cx.spawn(async move |this, cx| {
                // Gives up after a while: the next frame starts it again.
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let idle =
                        this.update(cx, |this, _| this.gpu.as_ref().is_none_or(GpuViewport::reclaim));
                    if idle.unwrap_or(true) {
                        break;
                    }
                }
                let _ = this.update(cx, |this, _| this.settling = None);
            }));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
    }

    /// Frees the GPU buffers of a preview or a picture on a worker thread (dropping a few
    /// hundred takes long enough to stall a frame), then reclaims the memory.
    fn free_preview(&mut self, old: Option<impl Send + 'static>, cx: &mut Context<Self>) {
        let Some(old) = old else { return };
        let gone = cx.background_executor().spawn(async move {
            #[cfg(target_os = "macos")]
            objc2::rc::autoreleasepool(|_| drop(old));
            #[cfg(not(target_os = "macos"))]
            drop(old);
        });
        cx.spawn(async move |this, cx| {
            gone.await;
            let _ = this.update(cx, |this, cx| this.reclaim_gpu(cx));
        })
        .detach();
    }

    /// The preview does not wait for its comparison with the one before. Large layer traces can
    /// own many allocations, so they are released off the UI thread, too.
    fn replace_report(&mut self, next: Option<Arc<Report>>, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.slices.result, next.clone());
        let history = self.slices.previous.take();
        let compared = cx.background_executor().spawn(async move {
            drop(history);
            next.map(|next| inspector::Previous::capture(old.as_deref(), &next))
        });
        self.slices.comparing = Some(cx.spawn(async move |this, cx| {
            let previous = compared.await;
            let _ = this.update(cx, |this, cx| {
                this.keep_end_of_inspector();
                this.slices.previous = previous;
                cx.notify();
            });
        }));
    }

    /// Frees the slices and their GPU copy.
    fn drop_slices(&mut self, cx: &mut Context<Self>) {
        self.slices.anchor_z = self.viewed_z();
        self.replace_report(None, cx);
        self.slices.file = None;
        self.slices.profiles = None;
        self.slices.key = None;
        self.slices.shown_layers = 0;
        self.playback.publish(0, false);
        #[cfg(target_os = "macos")]
        if let Some(old) = self.gpu.as_mut().and_then(GpuViewport::clear_preview) {
            self.free_preview(Some(old), cx);
        }
        self.refresh_picture(cx);
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
    }

    fn finish_slicing(&mut self, key: SliceKey, job: SliceJob, cx: &mut Context<Self>) {
        if self.slices.running != Some(key) {
            // Cancelled meanwhile.
            self.free_preview(job.buffers, cx);
            return;
        }
        // Retire this request. A completed stage stays in the shared cache.
        self.cancel_job();
        if key != self.slice_key() {
            // Only the job for the current plate and settings may land.
            self.free_preview(job.buffers, cx);
            self.ensure_sliced(cx);
            return;
        }
        let SliceJob {
            file,
            sliced,
            buffers,
            shown_layers: shown,
            elapsed,
        } = job;
        // Stay on the top layer if we were there; otherwise stay at the same
        // height, which keeps the view steady when the layer height changes.
        let previous_top_z = self.viewed_z().or(self.slices.anchor_z.take());
        self.slices.anchor_z = None;
        let last = shown.saturating_sub(1);
        self.route_index = None;
        self.top_layer = match previous_top_z {
            None => last,
            Some(z) => sliced.layers[..shown]
                .iter()
                .position(|l| l.span.top >= z - 1e-4)
                .unwrap_or(last),
        };
        self.slices.generation += 1;
        // Preserve the inspected move across changes to machine settings.
        let same_moves = self
            .slices
            .result
            .as_ref()
            .is_some_and(|old| old.machine.print.fingerprint() == sliced.machine.print.fingerprint());
        let count = buffers.as_ref().map_or(0, PreviewBuffers::move_count);
        self.playback.publish(count, same_moves);
        self.code_inspector
            .refresh(self.slices.result.as_deref(), &sliced, self.playback.current);
        if !self.slices.result.as_ref().is_some_and(|old| {
            old.machine.validation.fingerprint() == sliced.machine.validation.fingerprint()
        }) {
            self.warning_index = 0;
        }
        #[cfg(target_os = "macos")]
        if let (Some(gpu), Some(buffers)) = (self.gpu.as_mut(), buffers) {
            let old = gpu.set_preview(buffers, self.slices.generation);
            self.free_preview(old, cx);
        }
        #[cfg(not(target_os = "macos"))]
        drop(buffers);
        if !sliced
            .plan
            .branches
            .iter()
            .any(|b| Some(b.id) == self.graph_object)
        {
            self.graph_object = sliced.plan.branches.first().map(|b| b.id);
            self.inspection = None;
        }
        if self.inspection == Some(inspector::Selection::Slowdown) && !inspector::slows(&sliced) {
            self.inspection = Some(inspector::Selection::Kinematics);
        }
        self.refresh_procedure_selection(&sliced);
        self.slices.file = file;
        self.replace_report(Some(Arc::new(sliced)), cx);
        self.slices.profiles = Some((self.profiles.job.clone(), self.profiles.resolved.clone()));
        self.slices.key = Some(key);
        self.slices.shown_layers = shown;
        self.slices.elapsed = elapsed;
        self.changed(cx);
    }

    /// Layers that can be shown: those of the result that the GPU holds.
    fn layer_count(&self) -> usize {
        if self.slices.result.is_some() {
            self.slices.shown_layers
        } else {
            0
        }
    }

    fn set_top_layer(&mut self, layer: usize, cx: &mut Context<Self>) {
        let layer = layer.min(self.layer_count().saturating_sub(1));
        if self.playback.current.take().is_some() || layer != self.top_layer {
            self.code_inspector.clear_event();
            self.keep_end_of_inspector();
            self.top_layer = layer;
            self.route_index = None;
            self.changed(cx);
        }
    }

    /// Before its rows change: if the end of an open inspector is visible, it stays so.
    fn keep_end_of_inspector(&self) {
        let scroll = &self.summary_scroll;
        if self.inspection.is_some() && scroll.offset().y <= -scroll.max_offset().y + px(1.) {
            scroll.scroll_to_bottom();
        }
    }

    fn step_layer(&mut self, delta: isize, cx: &mut Context<Self>) {
        let layer = self.top_layer.saturating_add_signed(delta);
        self.set_top_layer(layer, cx);
    }

    /// The slider's position for the top layer, 0 to 1.
    fn slider_fraction(&self) -> f32 {
        let n = self.layer_count();
        if n > 1 {
            self.top_layer as f32 / (n - 1) as f32
        } else {
            1.0
        }
    }

    fn set_layer_from_slider(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let b = self.slider_bounds;
        let n = self.layer_count();
        if n == 0 || b.size.height <= px(0.) {
            return;
        }
        // The top of the track is the top layer.
        let t = 1.0 - (f32::from(y - b.origin.y) / f32::from(b.size.height)).clamp(0.0, 1.0);
        self.set_top_layer((t * (n - 1) as f32).round() as usize, cx);
    }

    fn step_option(&mut self, key: OptionKey, dir: i32, cx: &mut Context<Self>) {
        let object = self.option_scope(key);
        let mut options = self.effective_options(object);
        if key.step(&mut options, dir) {
            self.apply_option(key, object, options, cx);
        }
    }

    fn option_scope(&self, key: OptionKey) -> Option<ObjectId> {
        let own = matches!(key.group(), OptionGroup::Strength | OptionGroup::Bridges);
        self.selected.filter(|_| self.process_objects && own)
    }

    fn effective_options(&self, object: Option<ObjectId>) -> PrintOptions {
        let mut options = self.options;
        if let Some(local) = object.and_then(|id| self.overrides.get(&id)) {
            options.strength = local.resolve(options.strength);
            local.apply_shells(&mut options.planning);
        }
        options
    }

    fn apply_option(
        &mut self,
        key: OptionKey,
        object: Option<ObjectId>,
        options: PrintOptions,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = object {
            if self.plate.get(id).is_none() {
                return;
            }
            if !self.overrides.entry(id).or_default().capture(key, &options) {
                unreachable!("Objects have no {key:?} of their own");
            }
            self.plate_changed(cx);
        } else {
            self.update_global(key, options, cx);
        }
    }

    fn inherit(&mut self, id: ObjectId, key: OptionKey, cx: &mut Context<Self>) {
        self.editing = None;
        if let Some(local) = self.overrides.get_mut(&id) {
            match key {
                OptionKey::Walls => local.walls = None,
                OptionKey::TopLayers => local.top_layers = None,
                OptionKey::BottomLayers => local.bottom_layers = None,
                OptionKey::Infill => local.density = None,
                OptionKey::SparsePattern => local.sparse_pattern = None,
                OptionKey::InfillDirection => local.infill_degrees = None,
                OptionKey::SingleTopWall => local.top_one_wall = None,
                OptionKey::SingleFirstWall => local.only_one_wall_first_layer = None,
                OptionKey::SliceClosingRadius => local.slice_closing_radius_um = None,
                OptionKey::MinimumSparseArea => local.minimum_sparse_area_milli_mm2 = None,
                OptionKey::MonotonicSubTop => local.monotonic_sub_top = None,
                OptionKey::MonotonicBottom => local.monotonic_bottom = None,
                OptionKey::MonotonicTop => local.top_pattern = None,
                OptionKey::TopAreaThreshold => local.top_area_threshold_percent = None,
                OptionKey::ThinWalls => local.detect_thin_wall = None,
                OptionKey::OverhangWalls => local.detect_overhang_wall = None,
                OptionKey::GapFilter => local.filter_out_gap_fill_um = None,
                OptionKey::InfillConnectionLength => local.infill_connections = None,
                OptionKey::WallSeam => local.seam = None,
                OptionKey::SeamsAvoidOverhangs => local.seam_placement_away_from_overhangs = None,
                OptionKey::BridgeAngle => local.bridge_angle_degrees = None,
                OptionKey::BridgeFlow => local.bridge_flow_permille = None,
                OptionKey::ThickBridges => local.thick_bridges = None,
                _ => unreachable!(),
            }
            if *local == Overrides::default() {
                self.overrides.remove(&id);
            }
            self.plate_changed(cx);
        }
    }

    fn sync_bed(&mut self) {
        // Keep the camera aimed at the bed. Placement changes only through
        // explicit object operations such as Arrange.
        let [w, d] = self.plate.bed_size;
        let [nw, nd] = self.options.bed_size;
        self.camera.target += viewport::glam::Vec3::new((nw - w) * 0.5, (nd - d) * 0.5, 0.0);
        self.profiles.resolved.update_plate(&mut self.plate);
    }

    fn start_edit(&mut self, key: OptionKey, window: &mut Window, cx: &mut Context<Self>) {
        let object = self.option_scope(key);
        if self
            .editing
            .as_ref()
            .is_some_and(|e| e.key == key && e.object == object)
        {
            return;
        }
        self.commit_edit(cx);
        self.profiles.close();
        window.focus(&self.focus, cx);
        self.editing = Some(Editing {
            key,
            object,
            text: key.value_text(&self.effective_options(object)),
            fresh: true,
        });
        cx.notify();
    }

    /// Applies the value being typed, if it parses.
    fn commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editing.take() else { return };
        cx.notify();
        let mut options = self.effective_options(e.object);
        if !e.fresh
            && let Ok(v) = e.text.trim().replace(',', ".").parse::<f32>()
            && v.is_finite()
            && (e.key.set_value(&mut options, v) || e.object.is_some())
        {
            self.apply_option(e.key, e.object, options, cx);
        }
    }

    /// Keys while a field is being typed into. Returns whether it used the key.
    fn edit_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        match e.keystroke.key.as_str() {
            "enter" | "tab" => self.commit_edit(cx),
            "escape" => self.editing = None,
            "backspace" => {
                if edit.fresh {
                    edit.text.clear();
                } else {
                    edit.text.pop();
                }
                edit.fresh = false;
            }
            // Other keys do nothing while typing, so digits do not switch
            // modes.
            _ => {
                if let Some(c @ ("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "." | ",")) =
                    e.keystroke.key_char.as_deref()
                {
                    if edit.fresh {
                        edit.text.clear();
                        edit.fresh = false;
                    }
                    if edit.text.len() < 8 {
                        edit.text.push_str(c);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    fn field_scroll(&mut self, key: OptionKey, e: &ScrollEvent, cx: &mut Context<Self>) {
        if e.touch_phase == TouchPhase::Started {
            self.field_scroll = 0.0;
        }
        self.field_scroll += match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) / 30.0,
            ScrollDelta::Lines(l) => l.y,
        };
        let steps = self.field_scroll.trunc();
        if steps != 0.0 {
            self.field_scroll -= steps;
            self.editing = None;
            self.step_option(key, steps as i32, cx);
        }
        cx.stop_propagation();
    }

    /// Turns the camera to look from a fixed direction, keeping its target
    /// and distance.
    fn look_from(&mut self, yaw_deg: f32, pitch_deg: f32, cx: &mut Context<Self>) {
        self.camera.yaw = yaw_deg.to_radians();
        self.camera.pitch = pitch_deg.to_radians();
        self.changed(cx);
    }

    fn add_stl_dialog(&mut self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                Self::load_paths(this, paths, cx).await;
            }
        })
        .detach();
    }

    fn drop_paths(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = paths
            .paths()
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("stl")))
            .cloned()
            .collect();
        if paths.is_empty() {
            self.status = "Only .stl files can be dropped".into();
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| Self::load_paths(this, paths, cx).await)
            .detach();
    }

    /// Reads and parses files off the main thread, then adds them to the plate.
    async fn load_paths(this: gpui::WeakEntity<Self>, paths: Vec<PathBuf>, cx: &mut gpui::AsyncApp) {
        let _ = this.update(cx, |this, cx| {
            this.status = format!("Loading {} file(s)…", paths.len()).into();
            cx.notify();
        });
        let parsed = cx
            .background_executor()
            .spawn(async move {
                paths
                    .into_iter()
                    .map(|path| {
                        let name = path
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "object".into());
                        let mesh = std::fs::read(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|bytes| mesh::parse_stl(&bytes).map_err(|e| e.to_string()));
                        (name, mesh)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        let _ = this.update(cx, |this, cx| {
            let mut errors = Vec::new();
            let mut added = 0;
            for (name, mesh) in parsed {
                match mesh {
                    Ok(mesh) => {
                        if let Some(id) = this.plate.add(name.clone(), mesh) {
                            this.selected = Some(id);
                            added += 1;
                        }
                    }
                    Err(e) => errors.push(format!("{name}: {e}")),
                }
            }
            this.status = if errors.is_empty() {
                format!("Added {added} object(s)").into()
            } else {
                errors.join("; ").into()
            };
            if added > 0 {
                this.plate_changed(cx);
            } else {
                cx.notify();
            }
        });
    }

    // ---- objects --------------------------------------------------------

    fn select(&mut self, id: Option<ObjectId>, cx: &mut Context<Self>) {
        if self.selected != id {
            self.commit_edit(cx);
            self.selected = id;
            self.changed(cx);
        }
    }

    fn duplicate(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        if let Some(copy) = self.plate.duplicate(id) {
            if let Some(settings) = self.overrides.get(&id).copied() {
                self.overrides.insert(copy, settings);
            }
            self.selected = Some(copy);
            self.plate_changed(cx);
        }
    }

    fn toggle_visible(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        if let Some(o) = self.plate.get_mut(id) {
            o.visible = !o.visible;
            self.plate_changed(cx);
        }
    }

    fn delete(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        if self.plate.remove(id).is_some() {
            self.overrides.remove(&id);
            if self.selected == Some(id) {
                self.selected = None;
            }
            self.plate_changed(cx);
        }
    }

    fn reset_view(&mut self, cx: &mut Context<Self>) {
        let mut camera = OrbitCamera::for_bed(self.plate.bed_size);
        if let Some(b) = self.plate.visible_bounds() {
            camera.target = viewport::glam::Vec3::from(b.center());
        }
        self.camera = camera;
        self.changed(cx);
    }

    // ---- input ----------------------------------------------------------

    fn viewport_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.commit_edit(cx);
        self.profiles.close();
        self.drag = Some(Drag {
            button: e.button,
            last: e.position,
            travelled: 0.0,
        });
        cx.stop_propagation();
    }

    fn slider_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.slider_dragging = true;
        // A press on the thumb drags it from where it was grabbed instead
        // of jumping its centre to the cursor.
        let b = self.slider_bounds;
        let thumb = b.origin.y + b.size.height * (1.0 - self.slider_fraction());
        let offset = e.position.y - thumb;
        self.slider_grab = if f32::from(offset).abs() <= 8.0 {
            offset
        } else {
            px(0.)
        };
        self.set_layer_from_slider(e.position.y - self.slider_grab, cx);
        cx.stop_propagation();
    }

    fn slider_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.touch_phase == TouchPhase::Started {
            self.slider_scroll = 0.0;
        }
        // Trackpads send many small deltas: add them up into whole layers.
        self.slider_scroll += match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) / 20.0,
            ScrollDelta::Lines(l) => l.y,
        };
        let steps = self.slider_scroll.trunc();
        if steps != 0.0 {
            self.slider_scroll -= steps;
            self.step_layer(steps as isize, cx);
        }
        cx.stop_propagation();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        self.sidebar_visible = !self.sidebar_visible;
        self.sidebar_resizing = false;
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.sidebar_resizing {
            if e.pressed_button == Some(MouseButton::Left) {
                // The sidebar starts at the window's left edge.
                self.sidebar_width = f32::from(e.position.x).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                cx.notify();
            } else {
                self.sidebar_resizing = false;
            }
            return;
        }
        if self.playback.dragging {
            if e.pressed_button == Some(MouseButton::Left) {
                self.scrub(e.position.x, cx);
            } else {
                self.playback.dragging = false;
            }
            return;
        }
        if self.slider_dragging {
            if e.pressed_button == Some(MouseButton::Left) {
                self.set_layer_from_slider(e.position.y - self.slider_grab, cx);
            } else {
                self.slider_dragging = false;
            }
            return;
        }
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        // The button was released somewhere we did not hear about.
        if e.pressed_button != Some(drag.button) {
            self.drag = None;
            return;
        }
        let position = e.position;
        let dx = f32::from(position.x - drag.last.x);
        let dy = f32::from(position.y - drag.last.y);
        drag.last = position;
        drag.travelled += dx.abs() + dy.abs();
        match drag.button {
            MouseButton::Left => self.camera.orbit(dx, dy),
            MouseButton::Right | MouseButton::Middle => {
                self.camera
                    .pan(dx, dy, f32::from(self.viewport_bounds.size.height))
            }
            _ => return,
        }
        self.changed(cx);
    }

    fn mouse_up(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.sidebar_resizing = false;
        self.slider_dragging = false;
        self.playback.dragging = false;
        let Some(drag) = self.drag.take() else { return };
        // A left click that barely moved picks the object under the cursor.
        if drag.button == MouseButton::Left && drag.travelled < 4.0 && self.mode == Mode::Prepare {
            let b = self.viewport_bounds;
            let local = position - b.origin;
            let (origin, dir) = self.camera.ray(
                f32::from(local.x),
                f32::from(local.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            );
            let hit = self.plate.pick(origin.to_array(), dir.to_array());
            self.select(hit, cx);
        }
    }

    fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let steps = match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
            ScrollDelta::Lines(l) => l.y,
        };
        if steps != 0.0 {
            self.camera.zoom(steps);
            self.changed(cx);
        }
    }

    fn pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        self.camera.zoom(e.delta * 6.0);
        self.changed(cx);
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit_key(e, cx) || self.profile_key(e, cx) {
            cx.stop_propagation();
            return;
        }
        let m = &e.keystroke.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        let big = if m.shift { 10 } else { 1 };
        match (self.mode, e.keystroke.key.as_str()) {
            (Mode::Preview, "left") if self.playback.current.is_some() => self.step_move(-big, cx),
            (Mode::Preview, "right") if self.playback.current.is_some() => self.step_move(big, cx),
            (Mode::Preview, "home") if self.playback.current.is_some() => self.show_move(0, cx),
            (Mode::Preview, "end") if self.playback.current.is_some() => self.show_move(usize::MAX, cx),
            (Mode::Preview, "up" | "right") => self.step_layer(big, cx),
            (Mode::Preview, "down" | "left") => self.step_layer(-big, cx),
            (Mode::Preview, "pageup") => self.step_layer(10, cx),
            (Mode::Preview, "pagedown") => self.step_layer(-10, cx),
            (Mode::Preview, "home") => self.set_top_layer(0, cx),
            (Mode::Preview, "end") => self.set_top_layer(usize::MAX, cx),
            (_, "tab") if m.shift => self.toggle_sidebar(cx),
            (_, "1") => self.set_mode(Mode::Prepare, cx),
            (_, "2") => self.set_mode(Mode::Preview, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---- panels ---------------------------------------------------------

    /// The bar under the window title: mode tabs on the left, Slice plate
    /// on the right.
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let slicing = self.slices.running.is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(40.))
            .pr_3()
            .bg(rgb(TOP_BG))
            .border_b_1()
            .border_color(rgb(PANEL_BORDER))
            .child(
                div()
                    .id("toggle-sidebar")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(40.))
                    .h_full()
                    .cursor_pointer()
                    .text_color(rgb(TEXT_DIM))
                    .hover(|s| s.bg(rgb(0x3a3a40)).text_color(rgb(TEXT)))
                    .child(if self.sidebar_visible { "«" } else { "»" })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .child(
                tab("mode-prepare", "Prepare", self.mode == Mode::Prepare)
                    .on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Prepare, cx))),
            )
            .child(
                tab("mode-preview", "Preview", self.mode == Mode::Preview)
                    .on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Preview, cx))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .mr_4()
                    .child(self.status.clone()),
            )
            .child(
                button(
                    "slice-plate",
                    if slicing { "Slicing…" } else { "Slice plate" },
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Preview, cx))),
            )
    }

    /// The left side panel: Printer and Process sections, as other slicers
    /// lay it out.
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let printer = div()
            .flex()
            .flex_col()
            .pb_2()
            .child(self.render_profiles(cx))
            .child(self.render_settings(OptionGroup::Bed, cx))
            .child(
                div()
                    .id("toggle-profile")
                    .mx_3()
                    .mt_2()
                    .py_1()
                    .cursor_pointer()
                    .text_color(rgb(ACCENT_HOVER))
                    .child(if self.profile_open {
                        "▾ Motion and clearance"
                    } else {
                        "▸ Motion and clearance"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.commit_edit(cx);
                        s.profile_open = !s.profile_open;
                        cx.notify();
                    })),
            )
            .when(self.profile_open, |d| {
                d.child(self.render_settings(OptionGroup::Velocity, cx))
                    .child(self.render_settings(OptionGroup::Acceleration, cx))
                    .child(self.render_settings(OptionGroup::Clearance, cx))
                    .child(
                        hint("For objects printed one by one, as Bambu Studio checks them. Gantry height is measured above the nozzle.")
                            .px_3(),
                    )
            });

        let process_tabs = ProcessTab::ALL.into_iter().enumerate().fold(
            div()
                .flex()
                .flex_wrap()
                .text_xs()
                .gap_1()
                .px_3()
                .pt_2()
                .border_b_1()
                .border_color(rgb(PANEL_BORDER)),
            |row, (i, t)| {
                row.child(
                    sub_tab(("process-tab", i), t.title(), self.process_tab == t)
                        .px_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.commit_edit(cx);
                            this.process_tab = t;
                            cx.notify();
                        })),
                )
            },
        );
        let process = if self.process_objects {
            div()
                .flex()
                .flex_col()
                .child(self.render_tree(cx))
                .when(self.selected.is_some(), |d| {
                    d.child(self.render_settings(OptionGroup::Strength, cx))
                        .child(self.render_settings(OptionGroup::Bridges, cx))
                        .child(self.render_properties())
                })
        } else {
            div()
                .flex()
                .flex_col()
                .child(div().mt_2().child(process_tabs))
                .child(match self.process_tab {
                    ProcessTab::Speed => div()
                        .flex()
                        .flex_col()
                        .child(self.render_settings(OptionGroup::Filament, cx))
                        .child(self.render_settings(OptionGroup::Speed, cx))
                        .child(self.render_settings(OptionGroup::FeatureAcceleration, cx))
                        .child(self.render_settings(OptionGroup::Retraction, cx))
                        .child(hint("Set distance to zero to disable retraction.").px_3().pb_2())
                        .into_any_element(),
                    ProcessTab::Job => div()
                        .flex()
                        .flex_col()
                        .child(self.render_firmware(cx))
                        .child(self.render_settings(OptionGroup::Thermal, cx))
                        .child(self.render_settings(OptionGroup::Cooling, cx))
                        .child(self.render_settings(OptionGroup::Lifecycle, cx))
                        .child(hint(match self.profiles.resolved.procedures.policy {
                            slicer::procedures::FirmwarePolicy::Generic =>
                                "Set prime volume or park lift to zero to skip that action.",
                            slicer::procedures::FirmwarePolicy::X1Carbon { .. } =>
                                "These settings apply to the generic job. X1 Carbon scripts control priming and parking in the listing.",
                        }).px_3().pb_2())
                        .into_any_element(),
                    ProcessTab::Quality => div()
                        .flex()
                        .flex_col()
                        .child(self.render_settings(OptionGroup::Quality, cx))
                        .child(self.render_settings(OptionGroup::Bridges, cx))
                        .into_any_element(),
                    ProcessTab::Planning => self.render_planning(cx).into_any_element(),
                    ProcessTab::Strength => self.render_settings(OptionGroup::Strength, cx).into_any_element(),
                    t => div()
                        .p_3()
                        .child(hint(format!("{} settings are not available yet.", t.title())))
                        .into_any_element(),
                })
        };

        let scope = div()
            .flex()
            .p(px(2.))
            .rounded_full()
            .bg(rgb(FIELD_BG))
            .text_xs()
            .child(
                scope_pill("scope-global", "Global", !self.process_objects).on_click(cx.listener(
                    |this, _, _, cx| {
                        cx.stop_propagation();
                        this.commit_edit(cx);
                        this.process_objects = false;
                        cx.notify();
                    },
                )),
            )
            .child(
                scope_pill("scope-objects", "Objects", self.process_objects).on_click(cx.listener(
                    |this, _, _, cx| {
                        cx.stop_propagation();
                        this.commit_edit(cx);
                        this.process_objects = true;
                        cx.notify();
                    },
                )),
            );

        let panel = column()
            .w_full()
            .border_r_1()
            .id("sidebar")
            .overflow_y_scroll()
            .child(
                panel_header("printer-header", "Printer", self.printer_open, None).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.profiles.close();
                        this.printer_open = !this.printer_open;
                        cx.notify();
                    },
                )),
            )
            .when(self.printer_open, |d| d.child(printer))
            .child(
                panel_header(
                    "process-header",
                    "Process",
                    self.process_open,
                    Some(scope.into_any_element()),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.process_open = !this.process_open;
                    cx.notify();
                })),
            )
            .when(self.process_open, |d| d.child(process));
        div()
            .relative()
            .flex_none()
            .h_full()
            .w(px(self.sidebar_width))
            .child(panel)
            .child(
                // Drag handle along the right edge. Double-click restores the
                // default width.
                div()
                    .id("sidebar-resize")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(6.))
                    .cursor_col_resize()
                    .when(self.sidebar_resizing, |d| d.bg(rgb(ACCENT)))
                    .hover(|s| s.bg(rgba(ACCENT, 0.6)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if e.click_count >= 2 {
                                this.sidebar_width = SIDEBAR_DEFAULT;
                            } else {
                                this.sidebar_resizing = true;
                            }
                            cx.notify();
                        }),
                    ),
            )
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_px();
        for object in self.plate.objects() {
            let id = object.id;
            let selected = self.selected == Some(id);
            let visible = object.visible;
            list = list.child(
                div()
                    .id(("object", id.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(0x24402f)))
                    .when(!selected, |d| d.hover(|s| s.bg(rgb(0x35353b))))
                    .on_click(cx.listener(move |this, _, _, cx| this.select(Some(id), cx)))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(if !visible {
                                rgb(0x6a6a72)
                            } else if selected {
                                rgb(ACCENT)
                            } else {
                                rgb(TEXT)
                            })
                            .child(object.name.clone()),
                    )
                    .child(small_button(("copy", id.0), "Copy").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.duplicate(id, cx);
                        },
                    )))
                    .child(
                        small_button(("hide", id.0), if visible { "Hide" } else { "Show" }).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_visible(id, cx);
                            }),
                        ),
                    )
                    .child(small_button(("delete", id.0), "✕").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete(id, cx);
                        },
                    ))),
            );
        }
        if self.plate.objects().is_empty() {
            list = list.child(
                hint("No objects. Click Add STL above the view or drop .stl files on the window.").px_2(),
            );
        }

        section("Objects").child(
            div()
                .id("tree-scroll")
                .max_h(px(220.))
                .overflow_y_scroll()
                .child(list),
        )
    }

    fn render_properties(&self) -> impl IntoElement {
        let s = section("Selected object");
        let Some(object) = self.selected.and_then(|id| self.plate.get(id)) else {
            return s.child(hint("Select an object to see its properties."));
        };
        let [sx, sy, sz] = object.size();
        let c = object.world_bounds().center();
        s.child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ACCENT))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(object.name.clone()),
        )
        .child(prop_row("Size X", format!("{sx:.2} mm")))
        .child(prop_row("Size Y", format!("{sy:.2} mm")))
        .child(prop_row("Size Z", format!("{sz:.2} mm")))
        .child(prop_row("Triangles", group_thousands(object.triangle_count())))
        .child(prop_row("Position", format!("{:.1}, {:.1}", c[0], c[1])))
        .child(prop_row("Visible", if object.visible { "yes" } else { "no" }))
    }

    /// A group of settings: a row per setting with its label and a field
    /// showing the value and unit. Click a field to type a value; scroll
    /// over it to step. Settings with `names()` have buttons instead.
    fn render_settings(&self, group: OptionGroup, cx: &mut Context<Self>) -> impl IntoElement {
        let mut g = settings_group(group.title());
        let o = &self.options;
        let obstacle = slicer::Obstacle::in_settings(&self.plate, o.strength, &self.overrides, o.planning);
        for key in group.keys() {
            if matches!(
                key,
                OptionKey::ThinWalls
                    | OptionKey::OverhangWalls
                    | OptionKey::GapFilter
                    | OptionKey::GapSpeed
                    | OptionKey::SingleTopWall
                    | OptionKey::SingleFirstWall
                    | OptionKey::TopAreaThreshold
            ) && self.options.planning.classic.is_none()
            {
                continue;
            }
            if matches!(
                key,
                OptionKey::MinimumSparseArea
                    | OptionKey::MonotonicTop
                    | OptionKey::MonotonicBottom
                    | OptionKey::MonotonicSubTop
            ) && self.options.planning.surfaces.is_none()
            {
                continue;
            }
            if matches!(key, OptionKey::AuxiliaryFan | OptionKey::AuxiliaryOffLayers)
                && self.options.planning.job.auxiliary_fan.is_none()
            {
                continue;
            }
            let (spec, names) = (key.spec(), key.names());
            let ix = key as usize;
            let object = self.option_scope(key);
            let options = self.effective_options(object);
            // As in Studio.
            if key == OptionKey::SeamsAvoidOverhangs
                && !matches!(options.planning.seam, slicer::Seam::Aligned | slicer::Seam::Rear)
            {
                continue;
            }
            let editing = self
                .editing
                .as_ref()
                .filter(|e| e.key == key && e.object == object);
            let local = object
                .and_then(|id| self.overrides.get(&id))
                .is_some_and(|o| match key {
                    OptionKey::Walls => o.walls.is_some(),
                    OptionKey::TopLayers => o.top_layers.is_some(),
                    OptionKey::BottomLayers => o.bottom_layers.is_some(),
                    OptionKey::Infill => o.density.is_some(),
                    OptionKey::SparsePattern => o.sparse_pattern.is_some(),
                    OptionKey::InfillDirection => o.infill_degrees.is_some(),
                    OptionKey::SingleTopWall => o.top_one_wall.is_some(),
                    OptionKey::SingleFirstWall => o.only_one_wall_first_layer.is_some(),
                    OptionKey::SliceClosingRadius => o.slice_closing_radius_um.is_some(),
                    OptionKey::MinimumSparseArea => o.minimum_sparse_area_milli_mm2.is_some(),
                    OptionKey::MonotonicSubTop => o.monotonic_sub_top.is_some(),
                    OptionKey::MonotonicBottom => o.monotonic_bottom.is_some(),
                    OptionKey::MonotonicTop => o.top_pattern.is_some(),
                    OptionKey::TopAreaThreshold => o.top_area_threshold_percent.is_some(),
                    OptionKey::ThinWalls => o.detect_thin_wall.is_some(),
                    OptionKey::OverhangWalls => o.detect_overhang_wall.is_some(),
                    OptionKey::GapFilter => o.filter_out_gap_fill_um.is_some(),
                    OptionKey::InfillConnectionLength => o.infill_connections.is_some(),
                    OptionKey::WallSeam => o.seam.is_some(),
                    OptionKey::SeamsAvoidOverhangs => o.seam_placement_away_from_overhangs.is_some(),
                    OptionKey::BridgeAngle => o.bridge_angle_degrees.is_some(),
                    OptionKey::BridgeFlow => o.bridge_flow_permille.is_some(),
                    OptionKey::ThickBridges => o.thick_bridges.is_some(),
                    _ => false,
                });
            let unit = if editing.is_some_and(|e| !e.fresh) {
                spec.unit
            } else {
                key.unit(&options)
            };
            let value = match editing {
                Some(e) if e.fresh => div()
                    .px_0p5()
                    .rounded_sm()
                    .bg(rgb(0x2c5c40))
                    .child(e.text.clone()),
                Some(e) => div().child(format!("{}|", e.text)),
                None if matches!(
                    key,
                    OptionKey::SingleTopWall
                        | OptionKey::SingleFirstWall
                        | OptionKey::MonotonicTop
                        | OptionKey::SparsePattern
                        | OptionKey::SeamsAvoidOverhangs
                ) =>
                {
                    div().child(key.format(&options))
                }
                None => div().child(key.value_text(&options)),
            };
            g = g.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(spec.label))
                    .when(
                        object.is_none() && self.profiles.job.overrides.contains(key),
                        |d| {
                            d.child(
                                small_button(("reset-global", ix), "Reset")
                                    .text_color(rgb(ACCENT_HOVER))
                                    .on_click(cx.listener(move |s, _, _, cx| s.reset_global(key, cx))),
                            )
                        },
                    )
                    .when_some(object, |d, id| {
                        if local {
                            d.child(
                                small_button(("reset-opt", ix), "Reset")
                                    .text_color(rgb(ACCENT))
                                    .on_click(cx.listener(move |this, _, _, cx| this.inherit(id, key, cx))),
                            )
                        } else {
                            d.child(hint("Global"))
                        }
                    })
                    .when(names.is_empty(), |d| {
                        d.child(
                            div()
                                .id(("opt-field", ix))
                                .flex()
                                .items_center()
                                .w(px(if object.is_some() { 76. } else { 110. }))
                                .h(px(26.))
                                .px_2()
                                .rounded_sm()
                                .bg(rgb(FIELD_BG))
                                .border_1()
                                .border_color(if editing.is_some() {
                                    rgb(ACCENT)
                                } else {
                                    rgb(PANEL_BORDER)
                                })
                                .cursor_text()
                                .hover(|s| s.border_color(rgb(0x5a5a62)))
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.start_edit(key, window, cx)),
                                )
                                .on_scroll(cx.listener(move |this, e, _, cx| this.field_scroll(key, e, cx)))
                                .child(value)
                                .child(div().flex_1())
                                .child(div().text_xs().text_color(rgb(TEXT_DIM)).child(unit)),
                        )
                    }),
            );
            if !names.is_empty() {
                g = g.child(self.choices(key, object, &options, cx));
            }
            // Other algorithms make the bridges of all objects alike.
            let bridge = local
                && matches!(key, OptionKey::BridgeAngle | OptionKey::BridgeFlow | OptionKey::ThickBridges);
            if let Some(obstacle) = obstacle.filter(|_| bridge || key.needs_studio(&options)) {
                let why = inspector::obstacle_text(obstacle, &self.plate);
                let effect = match key {
                    OptionKey::MonotonicTop => "Rectilinear",
                    OptionKey::WallSeam => "Rear",
                    _ => "No effect",
                };
                let note = format!("{effect} without Studio's algorithms · {why}");
                g = g.child(hint(note).text_color(rgb(WARN)));
            }
        }
        if group == OptionGroup::Strength {
            g = g.child(self.shell_controls(cx));
        }
        if group == OptionGroup::Cooling {
            // Studio's cooling and ours read it the other way round.
            g = g.child(hint(match obstacle {
                None => "With a zero fan threshold, layers that take longer than the minimum layer time have the minimum fan.",
                Some(_) => "A zero fan threshold uses the maximum after the initial layers.",
            }));
            g = g.child(hint("A zero minimum layer time disables slowdown."));
        }
        g
    }

    /// A button for each value of a setting, for the job or for one object.
    fn choices(
        &self,
        key: OptionKey,
        object: Option<ObjectId>,
        options: &PrintOptions,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let now = key.get(options);
        let choice = |(i, &name): (usize, &&'static str)| {
            let value = i as f32;
            scope_pill(name, name, value == now).on_click(cx.listener(move |s, _, _, cx| {
                s.commit_edit(cx);
                let mut options = s.effective_options(object);
                if key.set_value(&mut options, value) {
                    s.apply_option(key, object, options, cx);
                }
            }))
        };
        div()
            .id(("opt-choices", key as usize))
            .flex()
            .flex_wrap()
            .gap_1()
            .text_xs()
            .rounded_md()
            .bg(rgb(FIELD_BG))
            .p(px(3.))
            .children(key.names().iter().enumerate().map(choice))
    }

    fn shell_controls(&self, cx: &mut Context<Self>) -> Div {
        use slicer::VerticalShell;
        #[derive(Clone, Copy)]
        enum Choice {
            Mode(VerticalShell),
            Narrow(bool),
            Floating(bool),
        }
        let object = self.option_scope(OptionKey::Walls);
        let current = self.effective_options(object).planning;
        let inherited = if object.is_some() {
            self.options.planning
        } else {
            self.profiles.resolved.inherited.planning
        };
        let option = |id, label, choice: Choice| {
            let active = match choice {
                Choice::Mode(v) => current.vertical_shell == v,
                Choice::Narrow(v) => current.detect_narrow_internal_solid_infill == v,
                Choice::Floating(v) => current.detect_floating_vertical_shell == v,
            };
            scope_pill(id, label, active).on_click(cx.listener(move |s, _, _, cx| {
                s.commit_edit(cx);
                let mut job = s.profiles.job.clone();
                let (mode, narrow, floating) = if let Some(id) = object {
                    let o = s.overrides.entry(id).or_default();
                    (
                        &mut o.vertical_shell,
                        &mut o.detect_narrow_internal_solid_infill,
                        &mut o.detect_floating_vertical_shell,
                    )
                } else {
                    let o = &mut job.overrides;
                    (
                        &mut o.vertical_shell,
                        &mut o.detect_narrow_internal_solid_infill,
                        &mut o.detect_floating_vertical_shell,
                    )
                };
                match choice {
                    Choice::Mode(v) => *mode = (v != inherited.vertical_shell).then_some(v),
                    Choice::Narrow(v) => {
                        *narrow = (v != inherited.detect_narrow_internal_solid_infill).then_some(v)
                    }
                    Choice::Floating(v) => {
                        *floating = (v != inherited.detect_floating_vertical_shell).then_some(v)
                    }
                }
                if let Some(id) = object {
                    if s.overrides[&id] == Overrides::default() {
                        s.overrides.remove(&id);
                    }
                    s.plate_changed(cx);
                } else {
                    s.set_job(Ok(job), cx);
                }
            }))
        };
        let row = || {
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .text_xs()
                .rounded_md()
                .bg(rgb(FIELD_BG))
                .p(px(3.))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .mt_2()
            .child("Ensure vertical shell thickness")
            .child(
                row()
                    .child(option(
                        "shell-off",
                        "Disabled",
                        Choice::Mode(VerticalShell::Disabled),
                    ))
                    .child(option(
                        "shell-partial",
                        "Partial",
                        Choice::Mode(VerticalShell::Partial),
                    ))
                    .child(option(
                        "shell-on",
                        "Enabled",
                        Choice::Mode(VerticalShell::Enabled),
                    )),
            )
            .child(div().mt_1().child("Detect narrow internal solid infill"))
            .child(
                row()
                    .child(option("narrow-on", "On", Choice::Narrow(true)))
                    .child(option("narrow-off", "Off", Choice::Narrow(false))),
            )
            .child(div().mt_1().child("Detect floating vertical shells"))
            .child(
                row()
                    .child(option("floating-on", "On", Choice::Floating(true)))
                    .child(option("floating-off", "Off", Choice::Floating(false))),
            )
            .when(!current.detect_narrow_internal_solid_infill, |d| {
                d.child(hint("Floating detection applies when narrow fill is on."))
            })
    }

    /// The vertical layer slider on the right of the view in Preview: the
    /// top layer's height above the track, its number below.
    fn render_layer_slider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.layer_count();
        let frac = self.slider_fraction();
        let (height, number) = match self
            .slices
            .result
            .as_ref()
            .and_then(|r| r.layers[..n].get(self.top_layer))
        {
            Some(l) => (format!("{:.2}", l.span.top), format!("{}", l.index + 1)),
            None => ("–".to_string(), "–".to_string()),
        };
        let this = cx.weak_entity();
        let label = |text: String| {
            div()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .bg(rgb(FIELD_BG))
                .text_xs()
                .text_center()
                .child(text)
        };
        div()
            .id("layer-slider")
            .absolute()
            .right(px(64.))
            .top(px(70.))
            .bottom(px(92.))
            .w(px(64.))
            .flex()
            .flex_col()
            .items_center()
            .gap_1p5()
            .py_2()
            .rounded_lg()
            .bg(rgba(PANEL_BG, 0.9))
            .border_1()
            .border_color(rgb(PANEL_BORDER))
            // Keep presses here from orbiting or panning the camera behind
            // the slider. Children see them first.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(Self::slider_scroll))
            .child(label(height))
            .child(
                step_button("layer-up", "+", self.top_layer + 1 < n)
                    .on_click(cx.listener(|this, _, _, cx| this.step_layer(1, cx))),
            )
            .child(
                // Wide hit area around a thin track.
                div()
                    .id("layer-track")
                    .flex_1()
                    .w(px(28.))
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::slider_mouse_down))
                    .child(
                        div()
                            .relative()
                            .h_full()
                            .w(px(4.))
                            .rounded_full()
                            .bg(rgb(0x4a4a52))
                            .child(
                                canvas(
                                    move |bounds, _, cx| {
                                        let _ = this.update(cx, |s, _| s.slider_bounds = bounds);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .bottom_0()
                                    .w_full()
                                    .h(relative(frac))
                                    .rounded_full()
                                    .bg(rgb(ACCENT)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(relative(1.0 - frac))
                                    .left(px(-5.))
                                    .mt(px(-7.))
                                    .size(px(14.))
                                    .rounded_full()
                                    .bg(rgb(0xffffff))
                                    .border_2()
                                    .border_color(rgb(ACCENT)),
                            ),
                    ),
            )
            .child(
                step_button("layer-down", "−", self.top_layer > 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_layer(-1, cx))),
            )
            .child(label(number))
    }

    /// Plate actions floating over the top of the view in Prepare.
    fn render_tool_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sep = || div().w_px().h(px(20.)).mx_1().bg(rgb(PANEL_BORDER));
        div()
            .absolute()
            .top_2()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .p_1()
                    .rounded_lg()
                    .bg(rgba(PANEL_BG, 0.92))
                    .border_1()
                    .border_color(rgb(PANEL_BORDER))
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        tool_button("tool-add", "＋ Add STL", true)
                            .on_click(cx.listener(Self::add_stl_dialog)),
                    )
                    .child(sep())
                    .child(
                        tool_button("tool-arrange", "Arrange", !self.plate.objects().is_empty()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.plate.arrange();
                                this.plate_changed(cx);
                            }),
                        ),
                    )
                    .child(
                        tool_button("tool-delete", "Delete", self.selected.is_some()).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.selected {
                                    this.delete(id, cx);
                                }
                            }),
                        ),
                    )
                    .child(
                        tool_button("tool-hide", "Hide / show", self.selected.is_some()).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.selected {
                                    this.toggle_visible(id, cx);
                                }
                            }),
                        ),
                    ),
            )
    }

    /// View buttons along the right edge of the view.
    fn render_view_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // (label, yaw, pitch) in degrees. Yaw 0 looks from +X.
        const VIEWS: [(&str, f32, f32); 5] = [
            ("Iso", -60.0, 30.0),
            ("Top", -90.0, 89.0),
            ("Front", -90.0, 0.0),
            ("Left", 180.0, 0.0),
            ("Right", 0.0, 0.0),
        ];
        let strip = div()
            .absolute()
            .right_2()
            .top(px(70.))
            .flex()
            .flex_col()
            .gap_0p5()
            .p_1()
            .rounded_lg()
            .bg(rgba(PANEL_BG, 0.92))
            .border_1()
            .border_color(rgb(PANEL_BORDER))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
        VIEWS
            .into_iter()
            .enumerate()
            .fold(strip, |strip, (i, (label, yaw, pitch))| {
                strip.child(
                    tool_button(("view", i), label, true)
                        .on_click(cx.listener(move |this, _, _, cx| this.look_from(yaw, pitch, cx))),
                )
            })
            .child(div().h_px().my_0p5().bg(rgb(PANEL_BORDER)))
            .child(
                tool_button("view-fit", "Fit", true)
                    .on_click(cx.listener(|this, _, _, cx| this.reset_view(cx))),
            )
    }

    fn render_viewport(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let viewport = div().relative().flex_1().h_full().overflow_hidden();

        #[cfg(target_os = "macos")]
        let viewport = match &self.gpu {
            Some(gpu) => viewport.child(gpu.native_view()),
            None => viewport.bg(rgb(0x404044)),
        };

        let preview = self.mode == Mode::Preview;
        let show_code = preview && self.code_inspector.open && self.slices.result.is_some();
        let summary_width = if show_code {
            (f32::from(self.viewport_bounds.size.width) - 164.).clamp(320., 468.)
        } else if self.pipeline_open {
            370.
        } else {
            308.
        };
        let running = self.slices.running.is_some();
        let centre_note = if !preview {
            None
        } else if self.plate.objects().iter().all(|o| !o.visible) {
            Some("Nothing to slice: add or show an object.")
        } else if self.layer_count() == 0 && running {
            Some("Slicing…")
        } else if self.slices_current() && self.slices.result.as_ref().is_some_and(|r| r.is_empty()) {
            Some("The visible objects gave no layers.")
        } else {
            None
        };
        // Old slices stay on screen while new ones are computed.
        let reslicing = preview && running && centre_note.is_none();
        let hint_text = if preview && self.playback.current.is_some() {
            "←/→ move · Shift for ×10 · Home / End · ↑/↓ return to layers"
        } else if preview {
            "↑/↓ or slider: layer · Shift for ×10 · Left-drag orbit · Right-drag pan · Wheel zoom"
        } else {
            "Left-drag orbit · Right/middle-drag pan · Wheel zoom · Click select"
        };

        viewport.child(
            // Transparent layer above the native view. `occlude` keeps mouse
            // input in GPUI, so orbit/pan/zoom work over the Metal layer.
            div()
                .id("viewport-input")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::viewport_mouse_down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::viewport_mouse_down))
                .on_mouse_down(MouseButton::Middle, cx.listener(Self::viewport_mouse_down))
                .on_scroll(cx.listener(Self::scroll))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            let scale = window.scale_factor();
                            // Track drags that leave the viewport, until release.
                            let weak = this.clone();
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Bubble {
                                    let _ = weak.update(cx, |s, cx| s.mouse_move(e, cx));
                                }
                            });
                            let weak = this.clone();
                            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Bubble {
                                    let _ = weak.update(cx, |s, cx| s.mouse_up(e.position, cx));
                                }
                            });
                            // Window-level, because an element's pinch handler
                            // is ignored after a key press until the mouse moves.
                            let weak = this.clone();
                            window.on_mouse_event(move |e: &PinchEvent, phase, _, cx| {
                                if phase == DispatchPhase::Bubble && bounds.contains(&e.position) {
                                    let _ = weak.update(cx, |s, cx| s.pinch(e, cx));
                                }
                            });
                            let _ = this.update(cx, |s, cx| {
                                s.viewport_bounds = bounds;
                                let mode = match s.mode {
                                    Mode::Preview if s.slices.result.is_some() => {
                                        let view = PreviewView {
                                            generation: s.slices.generation,
                                            top_layer: s.top_layer,
                                        };
                                        match (s.playback.current, s.inspection, s.graph_object) {
                                            (Some(current), _, _) => ViewMode::Playback {
                                                view,
                                                current,
                                                show_travel: s.playback.show_travel,
                                                color: s.playback.color,
                                            },
                                            (
                                                _,
                                                Some(inspector::Selection::Geometry(feature)),
                                                Some(id),
                                            ) => ViewMode::Inspect(view, Inspection { id, feature }),
                                            _ if s.wanted_picture().is_some() => ViewMode::Picture,
                                            _ if s.playback.count > 0
                                                && s.playback.color != viewport::ColorMode::Feature =>
                                            {
                                                ViewMode::Colored(view, s.playback.color)
                                            }
                                            _ => ViewMode::Preview(view),
                                        }
                                    }
                                    // Until slices arrive, keep showing the models.
                                    _ => ViewMode::Prepare,
                                };
                                let scene = SceneView {
                                    plate: &s.plate,
                                    area: Some(&s.profiles.resolved.area),
                                    selected: s.selected.filter(|_| s.mode == Mode::Prepare),
                                    mode,
                                };
                                // Centre Preview between the graph and the layer controls.
                                // Preserve the actual camera when returning to Prepare.
                                #[cfg(target_os = "macos")]
                                let mut camera = s.camera;
                                #[cfg(target_os = "macos")]
                                if preview {
                                    camera.pan(
                                        (summary_width - 128.) * 0.5,
                                        -16.,
                                        bounds.size.height.into(),
                                    );
                                }
                                #[cfg(target_os = "macos")]
                                if s.gpu
                                    .as_mut()
                                    .is_some_and(|gpu| gpu.draw(bounds, scale, s.revision, &camera, scene))
                                {
                                    s.reclaim_gpu(cx);
                                }
                                #[cfg(not(target_os = "macos"))]
                                let _ = (scale, scene, cx);
                            });
                        },
                    )
                    .size_full(),
                )
                .when_some(centre_note, |d, note| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .px_4()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(rgba(0x16181c, 0.85))
                                    .text_color(rgb(TEXT))
                                    .child(note),
                            ),
                    )
                })
                .when(reslicing, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_12()
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_lg()
                                    .bg(rgba(0x16181c, 0.85))
                                    .text_xs()
                                    .text_color(rgb(TEXT_DIM))
                                    .child("Re-slicing…"),
                            ),
                    )
                })
                .when(!preview, |d| d.child(self.render_tool_strip(cx)))
                .child(self.render_view_strip(cx))
                .when(show_code, |d| d.child(self.render_gcode(summary_width, cx)))
                .when(preview && !show_code, |d| {
                    // Slice summary in the top-left corner of the view.
                    d.child(
                        div()
                            .absolute()
                            .top_3()
                            .left_3()
                            .w(px(summary_width))
                            .id("slice-summary")
                            .track_scroll(&self.summary_scroll)
                            .max_h(px((f32::from(self.viewport_bounds.size.height) - 118.).max(260.)))
                            .overflow_y_scroll()
                            .rounded_lg()
                            .bg(rgba(PANEL_BG, 0.92))
                            .border_1()
                            .border_color(rgb(PANEL_BORDER))
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .child(self.render_slice_stats(cx)),
                    )
                })
                .when(preview && self.layer_count() > 0, |d| {
                    d.child(self.render_layer_slider(cx))
                })
                .when(preview && self.playback.count > 0, |d| {
                    d.child(self.render_colors(cx)).child(self.render_playback(cx))
                })
                .child(
                    div()
                        .absolute()
                        .bottom_2()
                        .left_3()
                        .text_xs()
                        .text_color(rgba(0xffffff, 0.45))
                        .right_3()
                        .flex()
                        .justify_between()
                        .when(
                            !preview
                                || self.playback.current.is_none()
                                || f32::from(self.viewport_bounds.size.width) > 1150.,
                            |d| d.child(hint_text),
                        )
                        .when_some(self.playback.current.filter(|_| preview), |d, index| {
                            let report = self.slices.result.as_ref().unwrap();
                            d.child(
                                div()
                                    .text_color(rgb(TEXT))
                                    .child(playback::move_readout(&report.machine, index)),
                            )
                        }),
                ),
        )
    }
}

impl Render for Slicer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(TOP_BG))
            .text_color(rgb(TEXT))
            .text_sm()
            .on_drop(cx.listener(Self::drop_paths))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(0x2c3a32)))
            .child(self.render_title_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar_visible, |d| d.child(self.render_sidebar(cx)))
                    .child(self.render_viewport(cx)),
            )
    }
}

fn main() {
    let initial: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Experimental Slicer".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Slicer::new(window, cx)),
        );
        cx.spawn(async move |cx| match window.await {
            Ok(handle) => {
                if !initial.is_empty() {
                    let _ = handle.update(cx, |_, _, cx| {
                        let weak = cx.weak_entity();
                        cx.spawn(async move |_, cx| Slicer::load_paths(weak, initial, cx).await)
                            .detach();
                    });
                }
            }
            Err(e) => eprintln!("failed to open window: {e}"),
        })
        .detach();
        cx.activate(true);
    });
}
