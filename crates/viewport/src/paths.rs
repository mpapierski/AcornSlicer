//! Keep each object-local output in its own GPU buffers. Placement changes
//! only update uniforms for layer views. Ordered moves use plate coordinates.
//! Weak references let the usual preview budget and background release
//! determine the lifetime of the buffers.
use crate::preview::{PreviewBuffers, VertexChunks};
use bytemuck::{Pod, Zeroable};
use mesh::ObjectId;
use slicer::{
    Branch, Cuts, Fingerprint, Heights, InfillPaths, LayerId, LayerPort, LayerStack, PlacedPaths, Point,
    Regions, Report, WallPaths,
};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Feature {
    Contours,
    Regions,
    Walls,
    Interior,
    TopMask,
    BottomMask,
    TopArea,
    BottomArea,
    SparseArea,
    TopSkin,
    BottomSkin,
    Infill,
}

impl Feature {
    pub const ALL: [Self; 12] = [
        Self::Contours,
        Self::Regions,
        Self::Walls,
        Self::Interior,
        Self::TopMask,
        Self::BottomMask,
        Self::TopArea,
        Self::BottomArea,
        Self::SparseArea,
        Self::TopSkin,
        Self::BottomSkin,
        Self::Infill,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Contours => "Contours",
            Self::Regions => "Regions",
            Self::Walls => "Walls",
            Self::Interior => "Fill area",
            Self::TopMask => "Top mask",
            Self::BottomMask => "Bottom mask",
            Self::TopArea => "Top area",
            Self::BottomArea => "Bottom area",
            Self::SparseArea => "Sparse area",
            Self::TopSkin => "Top skin",
            Self::BottomSkin => "Bottom skin",
            Self::Infill => "Infill",
        }
    }

    pub fn is_path(self) -> bool {
        matches!(
            self,
            Self::Walls | Self::TopSkin | Self::BottomSkin | Self::Infill
        )
    }

    pub fn regions(self, b: &Branch) -> Option<&LayerPort<Regions>> {
        Some(match self {
            Self::Regions => &b.regions,
            Self::Interior => &b.interior,
            Self::TopMask => &b.top_mask,
            Self::BottomMask => &b.bottom_mask,
            Self::TopArea => &b.top_area,
            Self::BottomArea => &b.bottom_area,
            Self::SparseArea => &b.sparse_area,
            _ => return None,
        })
    }

    fn color(self) -> [u8; 4] {
        match self {
            Self::TopSkin | Self::TopMask | Self::TopArea => [80, 222, 164, 255],
            Self::BottomSkin | Self::BottomMask | Self::BottomArea => [195, 146, 255, 255],
            Self::Infill | Self::SparseArea => [55, 190, 255, 255],
            _ => [100, 232, 186, 255],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Inspection {
    pub id: ObjectId,
    pub feature: Feature,
}

/// A segment instance expands into faces in vs_path.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Stroke {
    ends: [f32; 4],
    // Bottom, top, width, zero-based layer.
    info: [f32; 4],
    color: [u8; 4],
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
    pub motion: Option<Arc<Motion>>,
}

pub(crate) struct Motion {
    pub strokes: VertexChunks,
    pub count: u32,
}

impl Motion {
    /// A single instance per move, in absolute plate space. Scrubbing only
    /// changes draw ranges, including when a later object returns to layer 1.
    fn upload(report: &Report, device: &wgpu::Device, cancel: &AtomicBool) -> Option<Self> {
        use slicer::{Fill, MoveKind};
        let plan = &report.run.value;
        let mut strokes = Vec::with_capacity(plan.moves.len());
        for (from, m) in plan.segments() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let [x, y, z] = from.map(|v| v as f32 / 1000.);
            let [u, v, w] = m.to.map(|v| v as f32 / 1000.);
            let (mut color, profile) = match m.kind {
                MoveKind::Wall { depth } => (wall_color(depth), 255),
                MoveKind::Line(Fill::Bottom) => (Feature::BottomSkin.color(), 128),
                MoveKind::Line(Fill::Top) => (Feature::TopSkin.color(), 128),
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
        Some(Self {
            strokes: VertexChunks::upload(device, "print moves", &strokes, cancel)?,
            count: strokes.len() as u32,
        })
    }
}

fn wall_color(depth: u8) -> [u8; 4] {
    if depth == 0 {
        [255, 166, 55, 255]
    } else {
        [255, 107, 65, 255]
    }
}

type CacheKey = (Feature, Fingerprint, Heights, usize);
#[derive(Default, Clone)]
pub struct PathCache(Arc<Mutex<Buffers>>);

#[derive(Default)]
struct Buffers {
    features: HashMap<CacheKey, Weak<FeatureBuffers>>,
    motion: HashMap<Fingerprint, Weak<Motion>>,
}

enum Geometry<'a> {
    Contours(&'a Cuts),
    Regions(Vec<&'a Regions>),
    Walls(&'a LayerStack<WallPaths>),
    Lines(&'a LayerStack<InfillPaths>),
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
            Feature::TopSkin => (Self::Lines(&part.top_skin), part.top_skin.fingerprint()),
            Feature::BottomSkin => (Self::Lines(&part.bottom_skin), part.bottom_skin.fingerprint()),
            Feature::Infill => (Self::Lines(&part.infill), part.infill.fingerprint()),
            _ => {
                let port = feature.regions(branch).unwrap();
                let (layers, hashes): (Vec<_>, Vec<_>) = (0..part.walls.len())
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
            Self::Regions(regions) => regions[i].iter().map(Vec::len).sum(),
            Self::Walls(walls) => walls[i].loops.iter().map(|w| w.points.len()).sum(),
            Self::Lines(lines) => lines[i].segments.len(),
        }
    }
    fn append(&self, feature: Feature, i: usize, span: mesh::LayerSpan, out: &mut Vec<Stroke>) {
        let mut path = |points: &[Point], closed: bool, width: f32, mut color: [u8; 4]| {
            // vs_path uses the spare alpha channel to select the stroke profile.
            color[3] = if closed {
                255
            } else if matches!(feature, Feature::TopSkin | Feature::BottomSkin) {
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
                for r in regions[i] {
                    path(r, true, 0.16, feature.color());
                }
            }
            Self::Walls(walls) => {
                for w in &walls[i].loops {
                    path(
                        &w.points,
                        true,
                        walls[i].width_um as f32 / 1000.,
                        wall_color(w.depth),
                    );
                }
            }
            Self::Lines(lines) => {
                for line in &lines[i].segments {
                    path(line, false, lines[i].width_um as f32 / 1000., feature.color());
                }
            }
        }
    }
}

impl PathCache {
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
        for (part, outputs) in objects {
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
                features.push((feature, buffers));
            }
            parts.push(PathPart {
                id: part.id,
                xy: part.offset(),
                features,
            });
        }
        // Preserve the layer preview first. A truncated by-object plan
        // cannot be replayed as a prefix of visible layers.
        let moves = report.run.value.moves.len();
        let motion =
            if layers == report.layers.len() && moves > 0 && moves <= remaining.min(u32::MAX as usize) {
                let key = report.run.value.fingerprint();
                let cached = self.0.lock().unwrap().motion.get(&key).and_then(Weak::upgrade);
                if let Some(motion) = cached {
                    Some(motion)
                } else {
                    let motion = Arc::new(Motion::upload(report, device, cancel)?);
                    self.0.lock().unwrap().motion.insert(key, Arc::downgrade(&motion));
                    Some(motion)
                }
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
