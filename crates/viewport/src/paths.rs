//! Keep each object-local output in its own GPU buffers. Placement changes
//! only update uniforms. Weak references let the usual preview budget and
//! background release determine the lifetime of the buffers.
use crate::preview::{PreviewBuffers, VertexChunks};
use bytemuck::{Pod, Zeroable};
use mesh::ObjectId;
use slicer::{Fingerprint, Heights, LayerId, LayerPort, Point, Regions, Report};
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
    Infill,
}

impl Feature {
    pub const ALL: [Self; 5] = [
        Self::Contours,
        Self::Regions,
        Self::Walls,
        Self::Interior,
        Self::Infill,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Contours => "Contours",
            Self::Regions => "Regions",
            Self::Walls => "Walls",
            Self::Interior => "Fill area",
            Self::Infill => "Infill",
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
}

type CacheKey = (Feature, Fingerprint, Heights, usize);
#[derive(Default, Clone)]
pub struct PathCache(Arc<Mutex<HashMap<CacheKey, Weak<FeatureBuffers>>>>);

struct Geometry<'a> {
    contours: &'a slicer::Cuts,
    regions: Vec<&'a Regions>,
    interior: Vec<&'a Regions>,
    part: &'a slicer::PlacedPaths,
}
impl Geometry<'_> {
    fn count(&self, i: usize) -> usize {
        let mut n = self.contours.layers[i]
            .iter()
            .map(|c| c.points.len() - usize::from(!c.closed))
            .sum::<usize>();
        for r in [self.regions[i], self.interior[i]] {
            n += r.iter().map(Vec::len).sum::<usize>();
        }
        n + self.part.walls[i]
            .loops
            .iter()
            .map(|w| w.points.len())
            .sum::<usize>()
            + self.part.infill[i].segments.len()
    }
    fn append(&self, feature: Feature, i: usize, span: mesh::LayerSpan, out: &mut Vec<Stroke>) {
        let mut path = |points: &[Point], closed: bool, width: f32, mut color: [u8; 4]| {
            color[3] = if closed { 255 } else { 0 };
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
        match feature {
            Feature::Contours => {
                for c in self.contours.layers[i].iter() {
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
            Feature::Regions | Feature::Interior => {
                let rings = if feature == Feature::Regions {
                    self.regions[i]
                } else {
                    self.interior[i]
                };
                for r in rings {
                    path(r, true, 0.16, [100, 232, 186, 255]);
                }
            }
            Feature::Walls => {
                for w in &self.part.walls[i].loops {
                    path(
                        &w.points,
                        true,
                        self.part.walls[i].width_um as f32 / 1000.,
                        if w.depth == 0 {
                            [255, 166, 55, 255]
                        } else {
                            [255, 107, 65, 255]
                        },
                    );
                }
            }
            Feature::Infill => {
                for line in &self.part.infill[i].segments {
                    path(
                        line,
                        false,
                        self.part.infill[i].width_um as f32 / 1000.,
                        [55, 190, 255, 255],
                    );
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
        for (branch, part) in report.plan.branches.iter().zip(&report.run.value.objects) {
            let contours = report.run.output(&branch.cut).unwrap();
            // The GPU still batches layers by feature. Combine only the ordered
            // layer digests and borrow geometry directly from the evaluation.
            let collect = |port: &LayerPort<Regions>| {
                let (layers, hashes): (Vec<_>, Vec<_>) = (0..contours.layers.len())
                    .map(|i| {
                        let layer = report.run.layer_output(port, LayerId(i)).unwrap();
                        (&**layer, layer.fingerprint())
                    })
                    .unzip();
                (layers, Fingerprint::of(&hashes))
            };
            let (regions, region_key) = collect(&branch.regions);
            let (interior, interior_key) = collect(&branch.interior);
            let geometry = Geometry {
                contours,
                regions,
                interior,
                part,
            };
            for (i, total) in counts.iter_mut().take(contours.layers.len()).enumerate() {
                *total += geometry.count(i);
            }
            objects.push((
                geometry,
                [
                    contours.fingerprint(),
                    region_key,
                    part.walls.fingerprint(),
                    interior_key,
                    part.infill.fingerprint(),
                ],
            ));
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
        self.0.lock().unwrap().retain(|_, entry| entry.strong_count() > 0);
        for (geometry, digests) in objects {
            let kept = layers.min(geometry.contours.layers.len());
            let mut features = vec![];
            for (feature, digest) in Feature::ALL.into_iter().zip(digests) {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let key = (feature, digest, report.run.value.heights, kept);
                let cached = self.0.lock().unwrap().get(&key).and_then(Weak::upgrade);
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
                    self.0.lock().unwrap().insert(key, Arc::downgrade(&buffers));
                    buffers
                };
                features.push((feature, buffers));
            }
            parts.push(PathPart {
                id: geometry.part.id,
                xy: geometry.part.offset(),
                features,
            });
        }
        let paths = Paths {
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
