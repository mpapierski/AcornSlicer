// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, based on PrusaSlicer
//! and Slic3r. GCode/SeamPlacer.cpp and .hpp (find_next_seam_in_layer,
//! find_seam_string, gather_all_seams_of_object and align_seam_points).
use super::{Scores, index::Index, place::ExternalTarget, spline};
use glam::{Vec2, Vec3};
use pipeline::{Artifact, LayerId, LayerStack, Result, Stage};
use std::hash::{Hash, Hasher};
use std::ops::Range;

const MIN_CHAIN: usize = 6;
const WIDTHS: f32 = 4.;
const MM_PER_SEGMENT: f32 = 4.;
const SNAP: f32 = 55. * std::f32::consts::PI / 180.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlignedSeam {
    /// Index in the layer's Candidates::points after the chain search.
    pub candidate: usize,
    /// Final object-local XY and physical slice Z before wall projection.
    pub position_mm: [f32; 3],
    /// Index in Alignment::chains. None retains the initial winner.
    pub chain: Option<usize>,
}

impl Hash for AlignedSeam {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.candidate.hash(state);
        self.position_mm.map(super::bits).hash(state);
        self.chain.hash(state);
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct SeamChain {
    /// Half-open span. Each member layer has one perimeter in the chain.
    /// Alignment::skipped_layer reports a possible gap below the seed.
    pub layers: Range<usize>,
    pub seed_layer: LayerId,
    /// Number of cubic B-spline segments, zero for a degenerate fit.
    pub segments: usize,
}

#[derive(Hash)]
pub struct Alignment {
    /// Indexed by layer, then by external perimeter in Candidates::perimeters.
    pub layers: Vec<Vec<AlignedSeam>>,
    pub chains: Vec<SeamChain>,
    // Only the rounded XY targets and necessary concave corner indices
    // enter layer keys. Neither Z nor chain diagnostics are dependencies.
    pub(super) external: LayerStack<Vec<ExternalTarget>>,
}

impl Alignment {
    /// The downward search can skip the layer immediately below the
    /// seed. Use the actual assignments, including at a split or merge.
    pub fn skipped_layer(&self, id: usize) -> Option<LayerId> {
        let chain = self.chains.get(id)?;
        let prior = chain.seed_layer.0.checked_sub(1)?;
        (chain.layers.contains(&prior) && !self.layers[prior].iter().any(|s| s.chain == Some(id)))
            .then_some(LayerId(prior))
    }
}

struct Layer<'a> {
    scores: &'a Scores,
    index: Index<'a>,
    seams: Vec<AlignedSeam>,
}

impl<'a> Layer<'a> {
    fn new(scores: &'a Scores) -> Self {
        Self {
            scores,
            index: Index::new(&scores.candidates.points),
            seams: scores
                .winners
                .iter()
                .map(|&candidate| AlignedSeam {
                    candidate,
                    position_mm: scores.position_mm(candidate),
                    chain: None,
                })
                .collect(),
        }
    }

    fn perimeter(&self, point: usize) -> usize {
        self.scores.candidates.points[point].perimeter
    }

    fn next_seam(&self, projected: Vec2, radius: f32) -> Option<usize> {
        let mut best = None;
        let scores = self.scores;
        let nearest = self.index.nearest(projected, Some(radius), |i| {
            if self.seams[self.perimeter(i)].chain.is_some() {
                return false;
            }
            if best.is_none_or(|j| {
                scores.points[i]
                    .compare(&scores.points[j])
                    .then(i.cmp(&j))
                    .is_lt()
            }) {
                best = Some(i);
            }
            true
        })?;
        // Studio tests both proposals against the winner of the *nearest*
        // perimeter, even if the best nearby point belongs to another one.
        let incumbent = scores.winners[self.perimeter(nearest)];
        [nearest, best?]
            .into_iter()
            .find(|&i| scores.not_much_worse(i, incumbent))
    }
}

#[derive(Clone, Copy)]
struct Pick {
    layer: usize,
    point: usize,
}

fn find_string(layers: &[Layer], start: Pick) -> Vec<Pick> {
    let source = &layers[start.layer];
    let radius =
        WIDTHS * source.scores.candidates.perimeters[source.perimeter(start.point)].width_mm();
    let mut chain = vec![start];
    let mut append = |i: usize, prev: &mut Pick| {
        let xy = layers[prev.layer].scores.candidates.points[prev.point].xy_mm;
        let Some(point) = layers[i].next_seam(xy.into(), radius) else {
            return false;
        };
        *prev = Pick { layer: i, point };
        chain.push(*prev);
        true
    };
    let mut previous = start;
    let mut down = start.layer;
    for i in start.layer + 1..layers.len() {
        if !append(i, &mut previous) {
            // SeamPlacer.cpp:1413–1438. Reversing at the top restarts
            // immediately below the seed. A failed search on a populated
            // layer also advances the cursor before the next lookup.
            // Treat an empty layer as a hard boundary in both directions.
            if !layers[i].seams.is_empty() && down > 0 && !layers[down - 1].seams.is_empty() {
                down -= 1;
            }
            break;
        }
    }
    previous = start;
    for i in (0..down).rev() {
        if !append(i, &mut previous) {
            break;
        }
    }
    chain
}

fn longest_string(layers: &[Layer], start: Pick) -> Vec<Pick> {
    let mut chain = find_string(layers, start);
    // Retry from sampled perimeters' original winners. Keep the initial
    // stride as the string grows and keep the first string on ties.
    let stride = 1 + chain.len() / 20;
    let mut index = stride; // index zero would repeat the original search
    while index < chain.len() {
        let Pick { layer, point } = chain[index];
        let source = &layers[layer];
        let point = source.scores.winners[source.perimeter(point)];
        let alternative = find_string(layers, Pick { layer, point });
        if alternative.len() > chain.len() {
            chain = alternative;
        }
        index += stride;
    }
    chain
}

fn finalize(layers: &mut [Layer], mut chain: Vec<Pick>, id: usize) -> SeamChain {
    let seed_layer = LayerId(chain[0].layer);
    chain.sort_unstable_by_key(|pick| pick.layer);
    let position = |i: usize| {
        let Pick { layer, point } = chain[i];
        Vec3::from(layers[layer].scores.position_mm(point))
    };
    let mut length = 0.;
    let mut samples = Vec::with_capacity(chain.len());
    let mut prev = position(0);
    for (i, pick) in chain.iter().enumerate() {
        let candidate = layers[pick.layer].scores.candidates.points[pick.point];
        let current = position(i);
        let step = current - prev;
        let turn = if i > 0 && i + 1 < chain.len() {
            let next = position(i + 1) - current;
            step.normalize_or_zero()
                .dot(next.normalize_or_zero())
                .clamp(-1., 1.)
                .acos()
        } else {
            0.
        };
        // Bends in the string across flat faces should not buy extra
        // spline segments. Sharp perimeter corners carry higher weights.
        let sign = if turn > 2. * candidate.angle_rad.abs() {
            -0.8
        } else {
            1.
        };
        length += sign * step.length();
        prev = current;
        samples.push(spline::Observation {
            z: current.z,
            xy: current.truncate(),
            weight: 1. / (0.1 + candidate.angle_penalty()),
        });
    }
    let segments = ((length / MM_PER_SEGMENT) as usize).clamp(1, chain.len() - 1);
    let fit = spline::fit(&samples, segments);
    for (i, &Pick { layer, point }) in chain.iter().enumerate() {
        let current = &mut layers[layer];
        let candidate = current.scores.candidates.points[point];
        let snap = (candidate.angle_rad.abs() / SNAP).powi(3).min(1.);
        let xy = match &fit {
            Some(fitted) => snap * samples[i].xy + (1. - snap) * fitted[i],
            None => samples[i].xy,
        };
        current.seams[candidate.perimeter] = AlignedSeam {
            candidate: point,
            position_mm: [xy.x, xy.y, samples[i].z],
            chain: Some(id),
        };
    }
    SeamChain {
        layers: chain[0].layer..chain.last().unwrap().layer + 1,
        seed_layer,
        segments: if fit.is_some() { segments } else { 0 },
    }
}

#[derive(Hash)]
pub(super) struct Align;

impl Stage for Align {
    type Input = LayerStack<Scores>;
    type Output = Alignment;
    const NAME: &'static str = "Seam alignment";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        format!("≥{MIN_CHAIN} layers · {WIDTHS} wall widths · {MM_PER_SEGMENT} mm spline segments")
    }

    fn run(&self, scores: &Self::Input) -> Result<Alignment> {
        let mut layers = Vec::with_capacity(scores.len());
        let mut seeds = Vec::new();
        for (layer, values) in scores.iter().enumerate() {
            layers.push(Layer::new(values));
            seeds.extend(values.winners.iter().map(|&point| Pick { layer, point }));
        }
        // Stable ties retain layer, then perimeter order.
        seeds.sort_by(|a, b| {
            scores[a.layer].points[a.point].compare(&scores[b.layer].points[b.point])
        });
        let mut chains = Vec::new();
        for seed in seeds {
            let perimeter = layers[seed.layer].perimeter(seed.point);
            // An alternative may have claimed a different perimeter on
            // this layer or missed the seed entirely. Retry until done.
            while layers[seed.layer].seams[perimeter].chain.is_none() {
                let chain = longest_string(&layers, seed);
                if chain.len() < MIN_CHAIN {
                    break;
                }
                chains.push(finalize(&mut layers, chain, chains.len()));
            }
        }
        let external = layers
            .iter()
            .map(|layer| {
                Artifact::new(
                    layer
                        .seams
                        .iter()
                        .map(|s| ExternalTarget::new(s, &layer.scores.candidates))
                        .collect(),
                )
            })
            .collect();
        Ok(Alignment {
            layers: layers.into_iter().map(|layer| layer.seams).collect(),
            chains,
            external: LayerStack::new(scores.schedule().clone(), external)?,
        })
    }

    fn bytes(out: &Alignment) -> usize {
        size_of::<Alignment>()
            + out.chains.capacity() * size_of::<SeamChain>()
            + out.layers.capacity() * size_of::<Vec<AlignedSeam>>()
            + out.external.len()
                * (size_of::<Artifact<Vec<ExternalTarget>>>() + size_of::<Vec<ExternalTarget>>())
            + out
                .layers
                .iter()
                .map(|l| l.capacity() * size_of::<AlignedSeam>())
                .sum::<usize>()
            + out
                .external
                .iter()
                .map(|l| l.capacity() * size_of::<ExternalTarget>())
                .sum::<usize>()
    }
}
