//! Keep each object-local output in its own GPU buffers. Placement changes
//! only update uniforms for feature views. Ordered moves use plate coordinates.
//! Weak references let the usual preview budget and background release
//! determine the lifetime of the buffers.
use crate::preview::{PreviewBuffers, VertexChunks};
use bytemuck::{Pod, Zeroable};
use mesh::ObjectId;
use slicer::{
    Branch, ConnectedInfill, Cuts, Fill, Fingerprint, Heights, InfillPaths, LayerId, LayerPort,
    LayerStack, PlacedPaths, Point, Regions, Report, WallPaths,
};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Feature {
    Contours,
    SliceClosing,
    Regions,
    Footprint,
    Interior,
    TopMask,
    BottomMask,
    TopArea,
    BottomArea,
    SparseArea,
    InternalSpan,
    ExternalSpan,
    Walls,
    /// Lines whose width can change: gap fill, walls too thin for a loop, and brims.
    Gaps,
    TopSkin,
    BottomSkin,
    SolidPaths,
    Infill,
    InternalBridge,
    ExternalBridge,
}

impl Feature {
    pub const ALL: [Self; 20] = [
        Self::Contours,
        Self::SliceClosing,
        Self::Regions,
        Self::Footprint,
        Self::Interior,
        Self::TopMask,
        Self::BottomMask,
        Self::TopArea,
        Self::BottomArea,
        Self::SparseArea,
        Self::InternalSpan,
        Self::ExternalSpan,
        Self::Walls,
        Self::Gaps,
        Self::TopSkin,
        Self::BottomSkin,
        Self::SolidPaths,
        Self::Infill,
        Self::InternalBridge,
        Self::ExternalBridge,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Contours => "Contours",
            Self::SliceClosing => "Slice closing",
            Self::Regions => "Regions",
            Self::Footprint => "Footprint",
            Self::Interior => "Fill area",
            Self::TopMask => "Top surface",
            Self::BottomMask => "Bottom surface",
            Self::TopArea => "Top area",
            Self::BottomArea => "Bottom area",
            Self::SparseArea => "Sparse area",
            Self::InternalSpan => "Over sparse",
            Self::ExternalSpan => "Over air",
            Self::Walls => "Walls",
            Self::Gaps => "Gaps and brims",
            Self::TopSkin => "Top skin",
            Self::BottomSkin => "Bottom skin",
            Self::SolidPaths => "Solid infill",
            Self::Infill => "Sparse infill",
            Self::InternalBridge => "Inner bridge",
            Self::ExternalBridge => "Air bridge",
        }
    }

    /// The lines that get printed. Others are areas.
    pub fn is_path(self) -> bool {
        matches!(
            self,
            Self::Walls
                | Self::Gaps
                | Self::TopSkin
                | Self::BottomSkin
                | Self::SolidPaths
                | Self::Infill
                | Self::InternalBridge
                | Self::ExternalBridge
        )
    }

    /// What the lines fill.
    pub fn is_area(self) -> bool {
        matches!(
            self,
            Self::Interior
                | Self::TopMask
                | Self::BottomMask
                | Self::TopArea
                | Self::BottomArea
                | Self::SparseArea
                | Self::InternalSpan
                | Self::ExternalSpan
        )
    }

    pub fn regions(self, b: &Branch) -> Option<&LayerPort<Regions>> {
        Some(match self {
            Self::SliceClosing | Self::Regions => &b.regions,
            Self::Footprint => &b.footprint,
            Self::Interior => &b.interior,
            Self::TopMask => &b.top_mask,
            Self::BottomMask => &b.bottom_mask,
            Self::TopArea => &b.top_area,
            Self::BottomArea => &b.bottom_area,
            Self::SparseArea => &b.sparse_area,
            Self::InternalSpan => b.bridge_areas(true),
            Self::ExternalSpan => b.bridge_areas(false),
            _ => return None,
        })
    }

    pub(crate) fn color(self) -> [u8; 4] {
        match self {
            Self::TopSkin | Self::TopMask | Self::TopArea => [80, 222, 164, 255],
            Self::BottomSkin | Self::BottomMask | Self::BottomArea => [195, 146, 255, 255],
            Self::SolidPaths => [231, 149, 235, 255],
            Self::Gaps => [255, 207, 100, 255],
            Self::InternalSpan | Self::InternalBridge => [245, 196, 74, 255],
            Self::ExternalSpan | Self::ExternalBridge => [255, 134, 85, 255],
            Self::Infill | Self::SparseArea => [55, 190, 255, 255],
            _ => [100, 232, 186, 255],
        }
    }
}

/// Of a vertical shell.
pub(crate) const SHELL: [u8; 4] = [255, 164, 86, 255];
/// Without enough below it.
pub(crate) const OVERHANG: [u8; 4] = [255, 108, 146, 255];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Inspection {
    pub id: ObjectId,
    pub feature: Feature,
}

/// Scalar channels in the ordered move buffer, selected by a draw uniform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ColorMode {
    #[default]
    Feature = 0,
    /// Achievable average speed over each move, on the same scale as Requested.
    Speed = 1,
    Flow = 2,
    Extrusion = 3,
    Requested = 4,
}

fn encode(value: f64, peak: f64) -> u8 {
    if peak == 0. {
        0
    } else {
        (255. * value / peak).round() as u8
    }
}

/// A segment instance expands into faces in vs_path.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Stroke {
    pub ends: [f32; 4],
    // Bottom, top, width, zero-based layer.
    pub info: [f32; 4],
    pub color: [u8; 4],
}

pub(crate) struct PathPart {
    pub id: ObjectId,
    pub xy: [f32; 2],
    pub features: Vec<(Feature, Arc<FeatureBuffers>)>,
}
pub(crate) struct FeatureBuffers {
    pub segments: VertexChunks,
    pub ends: Vec<u32>,
}
pub(crate) struct Paths {
    pub parts: Vec<PathPart>,
    pub layers: usize,
    pub dropped: usize,
    pub motion: Option<Motion>,
}

pub(crate) struct Motion {
    pub strokes: Arc<VertexChunks>,
    pub metrics: Arc<VertexChunks>,
    pub count: u32,
}

impl Motion {
    /// A single instance per move, in absolute plate space. Scrubbing only
    /// changes draw ranges, including when a later object returns to layer 1.
    fn strokes(report: &Report, device: &wgpu::Device, cancel: &AtomicBool) -> Option<VertexChunks> {
        use slicer::MoveKind;
        let plan = &report.machine.print;
        let mut strokes = Vec::with_capacity(plan.moves.len());
        for (from, m) in plan.segments() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let [x, y, z] = from.map(|v| v as f32 / 1000.);
            let [u, v, w] = m.to.map(|v| v as f32 / 1000.);
            let (mut color, profile) = match m.kind {
                MoveKind::Wall { depth } | MoveKind::OverhangWall { depth, .. } => {
                    (wall_color(depth), 255)
                }
                MoveKind::Line(Fill::InternalBridge) => (Feature::InternalBridge.color(), 128),
                MoveKind::Line(Fill::Bridge) => (Feature::ExternalBridge.color(), 128),
                MoveKind::Line(Fill::Bottom) => (Feature::BottomSkin.color(), 128),
                MoveKind::Line(Fill::Top) => (Feature::TopSkin.color(), 128),
                MoveKind::Line(Fill::Brim) => (Feature::Footprint.color(), 128),
                MoveKind::Line(Fill::Gap) => (Feature::Gaps.color(), 128),
                MoveKind::Line(Fill::ThinWall) => (wall_color(0), 255),
                MoveKind::Line(Fill::Solid) => (Feature::SolidPaths.color(), 128),
                MoveKind::Line(Fill::VerticalShell) => (SHELL, 128),
                MoveKind::Line(Fill::FloatingShell) => (OVERHANG, 128),
                MoveKind::Line(Fill::Sparse) => (Feature::Infill.color(), 0),
                MoveKind::Travel => ([255, 93, 161, 255], 0),
            };
            color[3] = profile;
            // A negative width marks travel. The first two values then
            // describe the actual Z endpoints instead of the bead extent.
            let layer = m.layer.0 as f32;
            let info = if m.kind == MoveKind::Travel {
                [z, w, -0.13, layer]
            } else {
                [
                    (m.to[2] - i64::from(m.height_um)) as f32 / 1000.,
                    w,
                    m.width_um as f32 / 1000.,
                    layer,
                ]
            };
            strokes.push(Stroke {
                ends: [x, y, u, v],
                info,
                color,
            });
        }
        VertexChunks::upload(device, "print moves", &strokes, cancel)
    }

    fn metrics(
        report: &Report,
        strokes: &VertexChunks,
        device: &wgpu::Device,
        cancel: &AtomicBool,
    ) -> Option<VertexChunks> {
        let peaks = &report.run.value.peaks;
        let machine = &report.machine;
        let scale = machine.kinematics.totals.requested_mm_s;
        let mut metrics = Vec::with_capacity(machine.speed.len());
        for (i, motion) in machine.kinematics.moves.iter().enumerate() {
            let rate = machine.speed[i];
            let deposit = machine.extrusion.deposits[i];
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            metrics.push([
                encode(rate.requested_mm_s, scale),
                encode(deposit.length_mm / motion.seconds, scale),
                encode(deposit.volume_mm3 / motion.seconds, peaks.flow_mm3_s),
                // A single filament area cancels in the ratio. Changing
                // diameter updates the mm legend and reuses this buffer.
                encode(deposit.volume_mm3, machine.extrusion.volumes.peak_mm3),
            ]);
        }
        strokes.upload_aligned(device, "move metrics", &metrics, cancel)
    }
}

pub(crate) fn wall_color(depth: u8) -> [u8; 4] {
    if depth == 0 {
        [255, 166, 55, 255]
    } else {
        [255, 107, 65, 255]
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum OrderedKey {
    Strokes(Fingerprint),
    Metrics(Fingerprint, Fingerprint, Fingerprint),
}

type CacheKey = (Feature, Fingerprint, Heights, usize);
#[derive(Default, Clone)]
pub struct PathCache(Arc<Mutex<Buffers>>);

#[derive(Default)]
struct Buffers {
    features: HashMap<CacheKey, Weak<FeatureBuffers>>,
    motion: HashMap<OrderedKey, Weak<VertexChunks>>,
}

enum Geometry<'a> {
    Contours(&'a Cuts),
    Regions(Vec<&'a Regions>),
    Gaps(&'a LayerStack<slicer::GapPaths>),
    Solids(&'a LayerStack<slicer::SolidPaths>),
    Walls(&'a LayerStack<WallPaths>),
    Lines(&'a LayerStack<InfillPaths>),
    Bridges(&'a LayerStack<slicer::BridgeLines>),
    Chains(&'a LayerStack<ConnectedInfill>),
}

impl<'a> Geometry<'a> {
    // GPU buffers batch all layers of one feature. Borrow the layer data and
    // use ordered child fingerprints for intermediate regions.
    fn collect(
        feature: Feature,
        r: &'a Report,
        branch: &Branch,
        part: &'a PlacedPaths,
    ) -> (Self, Fingerprint) {
        match feature {
            Feature::Contours => {
                let cuts = r.run.output(&branch.cut).unwrap();
                (Self::Contours(cuts), cuts.fingerprint())
            }
            Feature::Walls => (Self::Walls(&part.walls), part.walls.fingerprint()),
            Feature::Gaps => (Self::Gaps(&part.gap_paths), part.gap_paths.fingerprint()),
            Feature::SolidPaths => (Self::Solids(&part.solid_paths), part.solid_paths.fingerprint()),
            Feature::InternalBridge => (
                Self::Bridges(&part.internal_bridges),
                part.internal_bridges.fingerprint(),
            ),
            Feature::ExternalBridge => (
                Self::Bridges(&part.external_bridges),
                part.external_bridges.fingerprint(),
            ),
            Feature::TopSkin => (Self::Lines(&part.top_skin), part.top_skin.fingerprint()),
            Feature::BottomSkin => (Self::Lines(&part.bottom_skin), part.bottom_skin.fingerprint()),
            Feature::Infill => (
                Self::Chains(&part.connected_infill),
                part.connected_infill.fingerprint(),
            ),
            _ => {
                let port = feature.regions(branch).unwrap();
                // Only the contact layer has a distinct footprint. Don't
                // allocate duplicate region strokes for passthrough layers.
                let n = if feature == Feature::Footprint {
                    usize::from(
                        !part.walls.is_empty() && branch.footprint.node.id != branch.regions.node.id,
                    )
                } else {
                    part.walls.len()
                };
                let (layers, hashes): (Vec<_>, Vec<_>) = (0..n)
                    .map(|i| {
                        let layer = r.run.layer_output(port, LayerId(i)).unwrap();
                        (&**layer, layer.fingerprint())
                    })
                    .unzip();
                (Self::Regions(layers), Fingerprint::of(&hashes))
            }
        }
    }
    fn count(&self, i: usize) -> usize {
        match self {
            Self::Contours(cuts) => cuts.layers[i]
                .iter()
                .map(|c| c.points.len() - usize::from(!c.closed))
                .sum(),
            Self::Regions(regions) => regions.get(i).map_or(0, |r| r.iter().map(Vec::len).sum()),
            Self::Gaps(layers) => layers[i].paths.iter().map(|p| p.widths_um.len()).sum(),
            Self::Solids(layers) => layers[i].paths.iter().map(|p| p.points.len() - 1).sum(),
            Self::Walls(walls) => walls[i].loops.iter().map(|w| w.points.len()).sum(),
            Self::Lines(lines) => lines[i].segments.len(),
            Self::Bridges(lines) => lines[i].segments().count(),
            Self::Chains(lines) => lines[i].chains.iter().map(|chain| chain.len() - 1).sum(),
        }
    }
    fn append(&self, feature: Feature, i: usize, span: mesh::LayerSpan, out: &mut Vec<Stroke>) {
        let mut path = |points: &[Point], closed: bool, width: f32, mut color: [u8; 4]| {
            // vs_path uses the spare alpha channel to select the stroke profile.
            color[3] = if closed {
                255
            } else if matches!(
                feature,
                Feature::SolidPaths
                    | Feature::TopSkin
                    | Feature::BottomSkin
                    | Feature::InternalBridge
                    | Feature::ExternalBridge
            ) {
                128
            } else {
                0
            };
            let n = points.len();
            for j in 0..n.saturating_sub(usize::from(!closed)) {
                let p = points[j];
                let q = points[(j + 1) % n];
                if p != q {
                    out.push(Stroke {
                        ends: [p[0], p[1], q[0], q[1]].map(|x| x as f32 / 1000.),
                        info: [span.bottom, span.top, width, i as f32],
                        color,
                    });
                }
            }
        };
        match self {
            Self::Contours(cuts) => {
                for c in cuts.layers[i].iter() {
                    path(
                        &c.points,
                        c.closed,
                        0.13,
                        if c.closed {
                            [107, 198, 255, 255]
                        } else {
                            [255, 65, 66, 255]
                        },
                    );
                }
            }
            Self::Regions(regions) => {
                let Some(layer) = regions.get(i) else { return };
                for r in *layer {
                    path(r, true, 0.16, feature.color());
                }
            }
            Self::Gaps(layers) => {
                for p in &layers[i].paths {
                    for (edge, w) in p.segments() {
                        path(
                            &edge,
                            false,
                            w as f32 / 1000.,
                            if p.fill == Fill::ThinWall {
                                wall_color(0)
                            } else {
                                feature.color()
                            },
                        );
                    }
                }
            }
            Self::Solids(layers) => {
                for p in &layers[i].paths {
                    for (i, (edge, &free)) in p.points.windows(2).zip(&p.floating).enumerate() {
                        let color = if free {
                            OVERHANG
                        } else if p.vertical {
                            SHELL
                        } else {
                            feature.color()
                        };
                        path(edge, false, p.edge_width_um(i) as f32 / 1000., color);
                    }
                }
            }
            Self::Walls(walls) => {
                for w in &walls[i].loops {
                    path(
                        &w.points,
                        true,
                        w.width_um as f32 / 1000.,
                        wall_color(w.depth),
                    );
                }
            }
            Self::Chains(lines) => {
                for chain in &lines[i].chains {
                    path(
                        chain,
                        false,
                        lines[i].width_um as f32 / 1000.,
                        feature.color(),
                    );
                }
            }
            Self::Bridges(lines) => {
                for chain in &lines[i].paths {
                    path(
                        &chain.points,
                        false,
                        chain.width_um as f32 / 1000.,
                        feature.color(),
                    );
                }
            }
            Self::Lines(lines) => {
                for (line, width) in lines[i].edges() {
                    path(&line, false, width as f32 / 1000., feature.color());
                }
            }
        }
    }
}

impl PathCache {
    fn ordered_buffer(
        &self,
        key: OrderedKey,
        build: impl FnOnce() -> Option<VertexChunks>,
    ) -> Option<Arc<VertexChunks>> {
        if let Some(data) = self.0.lock().unwrap().motion.get(&key).and_then(Weak::upgrade) {
            return Some(data);
        }
        let data = Arc::new(build()?);
        self.0.lock().unwrap().motion.insert(key, Arc::downgrade(&data));
        Some(data)
    }

    /// One cache per device. The caller supplies its byte budget for all
    /// features, including the intermediate geometry available to the inspector.
    pub fn upload(
        &self,
        report: &Report,
        device: &wgpu::Device,
        budget: usize,
        cancel: &AtomicBool,
    ) -> Option<PreviewBuffers> {
        let mut counts = vec![0usize; report.layers.len()];
        let mut objects = vec![];
        for (branch, part) in report.plan.branches.iter().zip(&report.plate.objects) {
            let mut features = Vec::with_capacity(Feature::ALL.len());
            for feature in Feature::ALL {
                // Slice closing previews the public projection. Reuse its
                // buffers instead of counting and uploading the same edges twice.
                if feature == Feature::SliceClosing {
                    continue;
                }
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let (geometry, digest) = Geometry::collect(feature, report, branch, part);
                for (i, total) in counts.iter_mut().take(part.walls.len()).enumerate() {
                    *total += geometry.count(i);
                }
                features.push((feature, geometry, digest));
            }
            objects.push((part, features));
        }
        let mut remaining = budget / size_of::<Stroke>();
        let layers = counts
            .iter()
            .take_while(|&&n| {
                if n > remaining {
                    return false;
                }
                remaining -= n;
                true
            })
            .count();
        let mut parts = vec![];
        {
            let mut cache = self.0.lock().unwrap();
            cache.features.retain(|_, entry| entry.strong_count() > 0);
            cache.motion.retain(|_, entry| entry.strong_count() > 0);
        }
        let placements = report.run.output(&report.plan.placements)?;
        for ((part, outputs), placement) in objects.into_iter().zip(placements.iter()) {
            let kept = layers.min(part.walls.len());
            let mut features = vec![];
            for (feature, geometry, digest) in outputs {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let key = (feature, digest, report.plate.heights, kept);
                let cached = self.0.lock().unwrap().features.get(&key).and_then(Weak::upgrade);
                let buffers = if let Some(cached) = cached {
                    cached
                } else {
                    let mut data = vec![];
                    let mut ends = Vec::with_capacity(kept);
                    for (i, layer) in report.layers.iter().take(kept).enumerate() {
                        if cancel.load(Ordering::Relaxed) {
                            return None;
                        }
                        geometry.append(feature, i, layer.span, &mut data);
                        ends.push(data.len() as u32);
                    }
                    let segments = VertexChunks::upload(device, feature.label(), &data, cancel)?;
                    let buffers = Arc::new(FeatureBuffers { segments, ends });
                    self.0
                        .lock()
                        .unwrap()
                        .features
                        .insert(key, Arc::downgrade(&buffers));
                    buffers
                };
                if feature == Feature::Regions {
                    features.push((Feature::SliceClosing, buffers.clone()));
                }
                // Original mesh cuts precede the local section transform.
                // Keep their GPU buffers shareable across both XY frames.
                let source = placement.source_offset().map(|mm| mm as f32);
                if feature == Feature::Contours && source != part.offset() {
                    parts.push(PathPart {
                        id: part.id,
                        xy: source,
                        features: vec![(feature, buffers)],
                    });
                } else {
                    features.push((feature, buffers));
                }
            }
            parts.push(PathPart {
                id: part.id,
                xy: part.offset(),
                features,
            });
        }
        // Preserve the layer preview first. A truncated by-object plan
        // cannot be replayed as a prefix of visible layers.
        let moves = report.machine.print.moves.len();
        let move_budget = remaining * size_of::<Stroke>() / (size_of::<Stroke>() + size_of::<[u8; 4]>());
        let motion =
            if layers == report.layers.len() && moves > 0 && moves <= move_budget.min(u32::MAX as usize) {
                // Timing and feed edits reuse the entire XYZ stream. Only
                // changed retraction stop positions affect the speed profile.
                let m = &report.machine;
                let strokes = self.ordered_buffer(OrderedKey::Strokes(m.print.fingerprint()), || {
                    Motion::strokes(report, device, cancel)
                })?;
                let key = OrderedKey::Metrics(
                    m.extrusion.fingerprint(),
                    m.speed.fingerprint(),
                    m.kinematics.fingerprint(),
                );
                let metrics =
                    self.ordered_buffer(key, || Motion::metrics(report, &strokes, device, cancel))?;
                Some(Motion {
                    strokes,
                    metrics,
                    count: moves as u32,
                })
            } else {
                None
            };
        let paths = Paths {
            motion,
            parts,
            layers,
            dropped: report.layers.len() - layers,
        };
        Some(PreviewBuffers {
            paths: Some(paths),
            ..Default::default()
        })
    }
}
