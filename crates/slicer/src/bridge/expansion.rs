// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill
//! (PrintObject.cpp 3146–3705). See the parent module for attribution.
mod guides;
mod index;
mod trace;
use super::{
    BridgeAreas, BridgeCandidates, BridgeDirection, BridgeSurface, Detection, Surfaces,
    candidates::dense, footprint, surface_bytes,
};
use crate::{
    ConnectedInfill, FillAreas, Point, Regions, Segment,
    bead::Line,
    geometry::{self, Insets},
    stages::Normalize,
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Hash)]
struct Expansion {
    history: usize,
}
#[derive(Hash)]
struct Inputs {
    angle: u16,
    candidates: Artifact<BridgeCandidates>,
    fill: Artifact<FillAreas>,
    internal: Option<Internal>,
}
#[derive(Hash)]
struct Internal {
    round: Line,
    lower: Artifact<Window<FillAreas>>,
    guides: Artifact<ConnectedInfill>,
}
type History = Vec<Artifact<Regions>>;

pub(super) fn build(
    opts: &Detection,
    candidates: &LayerPort<BridgeCandidates>,
    guides: &LayerPort<ConnectedInfill>,
    partition: &LayerPort<FillAreas>,
    round: Line,
) -> LayerPort<BridgeAreas> {
    // Layer-to-layer distances above the bed use the normal layer height.
    // Studio applies the 90% height factor again when gathering sparse fill.
    let depth = |percent| round.width_um * percent / (100 * i64::from(opts.layer_um));
    let angle = opts.settings.angle_degrees;
    let lower = partition
        .window(-(depth(81).max(1) as i32)..=-1, Boundary::Empty)
        .unwrap();
    let guides = guides.window(-1..=-1, Boundary::Empty).unwrap();
    candidates
        .zip(partition)
        .zip(&lower.zip(&guides))
        .derive("Bridge expansion inputs", move |(now, below)| {
            let needed = !now.0.internal.is_empty();
            Inputs {
                angle: if needed || !now.0.external.is_empty() {
                    angle
                } else {
                    0
                },
                candidates: now.0.clone(),
                fill: now.1.clone(),
                internal: below.1.at(-1).filter(|_| needed).map(|guides| Internal {
                    round,
                    lower: below.0.clone(),
                    guides: guides.clone(),
                }),
            }
        })
        .scan(
            Artifact::default(),
            Expansion {
                history: depth(90) as usize,
            },
            |a| &a.history,
        )
}

fn union(a: &Regions, b: &Regions) -> Result<Regions> {
    geometry::normalize(&a.iter().chain(b).cloned().collect::<Regions>())
}
fn edges(area: &Regions) -> impl Iterator<Item = Segment> + '_ {
    area.iter().flat_map(|r| geometry::edges(r))
}

fn deep_fill(lower: &Window<FillAreas>, history: &History) -> Result<Regions> {
    let mut sparse = vec![];
    let mut solid = vec![];
    for f in lower.present() {
        sparse.extend(f.sparse.iter().cloned());
        solid.extend(dense(f)?);
    }
    for mask in history {
        solid.extend(mask.iter().cloned());
    }
    geometry::difference(
        &geometry::normalize(&sparse)?,
        &geometry::normalize(&solid)?,
    )
}

fn bounds(area: &Regions) -> [Point; 2] {
    let mut lo = [i64::MAX; 2];
    let mut hi = [i64::MIN; 2];
    for p in area.iter().flatten() {
        for j in 0..2 {
            lo[j] = lo[j].min(p[j]);
            hi[j] = hi[j].max(p[j]);
        }
    }
    [lo, hi]
}

// Sample the nearest anchor every 2 mm and vote for a perpendicular
// direction. Weight the mean in an 18° window on either side of each
// candidate. Angles differing by a half turn represent the same axis.
fn vote(area: &Regions, anchors: &[Segment]) -> BridgeDirection {
    let mut votes = std::collections::BTreeMap::<i32, i64>::new();
    let anchors: Vec<_> = anchors
        .iter()
        .map(|edge| edge.map(|p| p.map(|v| v as f64)))
        .collect();
    for ring in area {
        let mut carry = 0.;
        for [a, b] in geometry::edges(ring) {
            let (x, y) = ((b[0] - a[0]) as f64, (b[1] - a[1]) as f64);
            let d = x.hypot(y);
            carry += d;
            if carry <= 2000. {
                continue;
            }
            carry = 0.;
            let n = (d / 2000.).ceil() as usize;
            for k in 0..n {
                let t = k as f64 / n as f64;
                let sample = [a[0] as f64 + t * x, a[1] as f64 + t * y];
                let nearest = anchors.iter().min_by(|[a, b], [c, d]| {
                    geometry::distance2(sample, *a, *b)
                        .total_cmp(&geometry::distance2(sample, *c, *d))
                });
                if let Some([a, b]) = nearest {
                    let dir = BridgeDirection::radians((b[1] - a[1]).atan2(b[0] - a[0]));
                    *votes.entry(dir.0 as i32).or_default() += 1;
                }
            }
        }
    }
    let mut best = 0;
    let mut axis = BridgeDirection::default();
    for &center in votes.keys() {
        let (mut sum, mut score) = (0, 0);
        for (&angle, &count) in &votes {
            let delta = (angle - center + 90_000).rem_euclid(180_000) - 90_000;
            if delta.abs() <= 18_000 {
                score += count;
                sum += i64::from(center + delta) * count;
            }
        }
        if score > best {
            best = score;
            axis = BridgeDirection((sum / score + 90_000).rem_euclid(180_000) as u32);
        }
    }
    axis
}

fn clean(area: &Regions, pitch: i64) -> Result<Regions> {
    // Opening followed by closing at the same radius.
    let eroded = Insets::new(area).at(pitch)?;
    Insets::new(&super::grow(&eroded, 2 * pitch)?).at(pitch)
}

impl Expansion {
    fn surfaces(&self, inputs: &Inputs, history: &History) -> Result<Surfaces> {
        let Some(internal) = &inputs.internal else {
            return Ok(vec![]);
        };
        let round = internal.round;
        let lower = &internal.lower;
        round.validate()?;
        let p = round.pitch_um;
        let c = &inputs.candidates;
        let deep = super::grow(&deep_fill(lower, history)?, 3 * p / 2)?;
        let unsupported = Insets::new(&deep).at(9 * p / 2)?;
        if unsupported.is_empty() {
            return Ok(vec![]);
        }
        let mut forbidden = c.protected.clone();
        for mask in history {
            forbidden.extend(mask.iter().cloned())
        }
        let allowed = geometry::difference(&c.interior, &geometry::normalize(&forbidden)?)?;
        let mut expansion = geometry::intersection(&allowed, &deep)?;
        // Keep full-diameter beads off the preceding solid skin. The
        // expanded bank still participates in direction and anchor finding.
        let printable = geometry::intersection(&allowed, &lower.at(-1).unwrap().sparse)?;
        let bank = Insets::new(&expansion).at(p)?;
        let anchors = geometry::clip_segments(&bank, internal.guides.segments(), true)?;
        let forced = BridgeDirection::override_angle(inputs.angle)?;
        let mut order: Vec<_> = c.internal.iter().map(|s| (bounds(s), s)).collect();
        order.sort_by_key(|(bb, _)| bb[0]);
        if order.len() > 2 {
            let origin = order[0].0[1];
            order[1..].sort_by_key(|(bb, _)| {
                (bb[0][0] - origin[0]).pow(2) + (bb[0][1] - origin[1]).pow(2)
            });
        }
        let mut out: Surfaces = vec![];
        let boundary = super::grow(&c.interior, 13 * p / 10)?;
        let mut taken = vec![];
        for (_, seed) in order {
            let mut body = vec![];
            for island in
                geometry::components(&geometry::intersection(&super::grow(seed, p)?, &deep)?)
            {
                if !geometry::intersection(&island, &unsupported)?.is_empty() {
                    body.extend(island)
                }
            }
            if body.is_empty() {
                continue;
            }
            let limits = union(&body, &expansion)?;
            let mut lines: Vec<_> = edges(&boundary).chain(edges(&limits)).collect();
            let mut axis = forced
                .unwrap_or_else(|| vote(&body, if anchors.is_empty() { &lines } else { &anchors }));
            lines.extend_from_slice(&anchors);
            let mut mask = trace::construct(&body, &lines, round, axis)?;
            let near = super::grow(&mask, 3 * p)?;
            for prev in &out {
                if !geometry::intersection(&prev.area, &near)?.is_empty() {
                    if prev.direction != axis {
                        axis = prev.direction;
                        mask = trace::construct(&body, &lines, round, axis)?;
                    }
                    break;
                }
            }
            let mask = geometry::intersection(&clean(&mask, p)?, &limits)?;
            let mask = clean(&geometry::intersection(&mask, &allowed)?, p)?;
            let mask = geometry::difference(&geometry::intersection(&mask, &printable)?, &taken)?;
            if mask.is_empty() {
                continue;
            }
            expansion = geometry::difference(&expansion, &mask)?;
            taken = union(&taken, &mask)?;
            if let Some(s) = out.iter_mut().find(|s| s.direction == axis) {
                s.area = Artifact::new(union(&s.area, &mask)?);
            } else {
                out.push(BridgeSurface {
                    area: Artifact::new(mask),
                    direction: axis,
                });
            }
        }
        Ok(out)
    }
}

impl Stage for Expansion {
    type Input = (Artifact<Inputs>, Artifact<History>);
    type Output = BridgeAreas;
    const NAME: &'static str = "Bridge areas";
    fn settings(&self) -> String {
        format!("Per-island anchors · {} lower bridge layers", self.history)
    }
    fn run(&self, (inputs, history): &Self::Input) -> Result<BridgeAreas> {
        let air = &inputs.candidates.external;
        let external = Artifact::new(footprint(air)?);
        let external_surfaces = match BridgeDirection::override_angle(inputs.angle)? {
            Some(direction) if !external.is_empty() => Artifact::new(vec![BridgeSurface {
                area: external.clone(),
                direction,
            }]),
            _ => air.clone(),
        };
        let internal_surfaces = Artifact::new(self.surfaces(inputs, history)?);
        let internal = Artifact::new(footprint(&internal_surfaces)?);
        let mut next = vec![];
        if self.history > 0 {
            // The raw lower partition already includes the body of an
            // air bridge, but its bank can consume previously sparse fill.
            // That bank must not become space for another round bead.
            let bank = geometry::intersection(&external, &inputs.fill.sparse)?;
            next.push(if bank.is_empty() {
                internal.clone()
            } else {
                Artifact::new(union(&internal, &bank)?)
            });
            next.extend(history.iter().take(self.history - 1).cloned());
            while next.last().is_some_and(|r| r.is_empty()) {
                next.pop();
            }
        }
        let residual = |area: &Artifact<Regions>| {
            if (internal.is_empty() && external.is_empty()) || area.is_empty() {
                return Ok(area.clone());
            }
            Ok::<_, String>(Artifact::new(geometry::difference(
                &geometry::difference(area, &external)?,
                &internal,
            )?))
        };
        Ok(BridgeAreas {
            sparse: residual(&inputs.fill.sparse)?,
            top: residual(&inputs.fill.top)?,
            bottom: residual(&inputs.fill.bottom)?,
            landings: inputs.candidates.landings.clone(),
            internal,
            external,
            internal_surfaces,
            external_surfaces,
            history: Artifact::new(next),
        })
    }
    fn bytes(out: &BridgeAreas) -> usize {
        size_of::<BridgeAreas>()
            + [
                &out.sparse,
                &out.top,
                &out.bottom,
                &out.internal,
                &out.external,
            ]
            .into_iter()
            .map(|r| Normalize::bytes(r))
            .sum::<usize>()
            + surface_bytes(&out.internal_surfaces)
            + out.history.capacity() * size_of::<Artifact<Regions>>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vote_follows_strands_across_axis_wrap_and_ignores_distant_lines() {
        let area = vec![vec![[0, 0], [10000, 0], [10000, 10000], [0, 10000]]];
        let anchors = [[[0, 0], [10000, 10000]], [[-40000, 0], [-40000, 10000]]];
        assert_eq!(vote(&area, &anchors), BridgeDirection(135000));
        let anchors = [[[0, 0], [10000, 100]], [[10000, 9900], [0, 10000]]];
        let axis = vote(&area, &anchors);
        assert!(axis.0.abs_diff(90000) < 600);
        assert_eq!(axis, vote(&area, &[anchors[1], anchors[0]]));
    }

    #[test]
    fn trace_reaches_first_exterior_anchor_plus_one_bead_width() {
        let area = vec![vec![[1000, 0], [6000, 0], [6000, 5000], [1000, 5000]]];
        let anchors = [0, 500, 2500, 6500, 9000].map(|x| [[x, -100], [x, 5100]]);
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        let out = trace::construct(&area, &anchors, line, BridgeDirection(0)).unwrap();
        let [[lo, _], [hi, _]] = bounds(&out);
        assert_eq!((lo, hi), (100, 6900));
    }

    #[test]
    fn only_air_banks_in_sparse_material_survive_in_the_bounded_history() {
        let area = |lo, hi| Artifact::new(vec![vec![[lo, 0], [hi, 0], [hi, 3000], [lo, 3000]]]);
        let step = Expansion { history: 2 };
        let inputs = Inputs {
            candidates: Artifact::new(BridgeCandidates {
                external: Artifact::new(vec![BridgeSurface {
                    area: area(0, 4000),
                    direction: BridgeDirection(0),
                }]),
                ..Default::default()
            }),
            angle: 0,
            fill: Artifact::new(FillAreas {
                internal: None,
                top: Artifact::default(),
                bottom: area(0, 3000),
                sparse: area(3000, 6000),
            }),
            internal: None,
        };
        let first = step
            .run(&(Artifact::new(inputs), Artifact::default()))
            .unwrap();
        assert_eq!(*first.history[0], *area(3000, 4000));
        assert_eq!(*first.sparse, *area(4000, 6000));
        let blank = Artifact::new(Inputs {
            candidates: Artifact::default(),
            angle: 0,
            fill: Artifact::new(FillAreas {
                internal: None,
                top: Artifact::default(),
                bottom: Artifact::default(),
                sparse: area(0, 6000),
            }),
            internal: None,
        });
        let second = step.run(&(blank.clone(), first.history)).unwrap();
        assert!(second.history[0].is_empty());
        assert_eq!(*second.history[1], *area(3000, 4000));
        let third = step.run(&(blank, second.history)).unwrap();
        assert!(third.history.is_empty());
    }
}
