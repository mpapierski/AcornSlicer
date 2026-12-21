// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill
//! (PrintObject.cpp 3146–3705). See the parent module for attribution.
mod guides;
mod index;
mod trace;
use super::{
    BridgeAreas, BridgeCandidates, BridgeDirection, BridgeSurface, Detection, Surfaces, bounds,
    candidates::dense, footprint, surface_bytes,
};
use crate::{
    ConnectedInfill, FillAreas, Regions, Segment,
    bead::Line,
    geometry::{self, FinePolygons},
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
    turns: Option<Artifact<geometry::FineRegions>>,
}
type History = Vec<Artifact<Regions>>;

pub(super) fn build(
    opts: &Detection,
    candidates: &LayerPort<BridgeCandidates>,
    pass: &crate::connect::SparseLines,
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
    // Only automatic direction reads sub-µm turn detail. Keep that
    // dependency out of the scan key on empty and straight layers.
    let turns = match pass.contours.as_ref().filter(|_| angle == 0) {
        Some(contours) => contours.derive("Guide turns", |c| Some(c.inner.clone())),
        None => pass.connected.derive("Straight guides", |_| None),
    };
    let guides = pass
        .connected
        .zip(&turns)
        .window(-1..=-1, Boundary::Empty)
        .unwrap();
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
                candidates: BridgeCandidates::coverage(&now.0),
                fill: now.1.clone(),
                internal: below.1.at(-1).filter(|_| needed).map(|guides| Internal {
                    round,
                    lower: below.0.clone(),
                    guides: guides.0.clone(),
                    turns: if now.1.internal.is_some() && guides.0.turns > 0 {
                        (*guides.1).clone()
                    } else {
                        None
                    },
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

fn deep_fill(lower: &Window<FillAreas>, history: &History) -> Result<FinePolygons> {
    let mut sparse = vec![];
    let mut solid = vec![];
    for f in lower.present() {
        sparse.extend(f.sparse.iter().cloned());
        solid.extend(dense(f)?);
    }
    // PrintObject.cpp 3169–3173 and 3499. Only the original surfaces
    // are closed. Subtract the accepted bridge outlines afterwards.
    let sparse = FinePolygons::new(&geometry::normalize(&sparse)?).close()?;
    let solid = FinePolygons::new(&geometry::normalize(&solid)?).close()?;
    let mut free = sparse.difference(&solid)?;
    for mask in history {
        free = free.difference(&FinePolygons::new(mask))?;
    }
    Ok(free)
}

// Sample the nearest anchor every 2 mm and vote for a perpendicular
// direction. Weight the mean in an 18° window on either side of each
// candidate. Angles differing by a half turn represent the same axis.
type Votes = std::collections::BTreeMap<i32, i64>;
fn samples(area: &Regions, anchors: &index::Index) -> Votes {
    let mut votes = Votes::new();
    let scale = FinePolygons::UNITS_PER_UM as f64;
    for ring in area {
        let mut carry = 0.;
        for &[a, b] in ring.array_windows() {
            let (x, y) = ((b[0] - a[0]) as f64, (b[1] - a[1]) as f64);
            let d = x.hypot(y);
            carry += d;
            if carry <= 2000. {
                continue;
            }
            carry = 0.;
            let n = (d / 2000.).ceil() as usize;
            // Studio takes single-precision steps and truncates each
            // sample to its 10 nm coordinate grid before the lookup.
            let step = (d * scale / n as f64) as f32;
            for k in 0..n {
                let t = f64::from(k as f32 * step) / d;
                let sample = std::array::from_fn(|i| (a[i] as f64 * scale + t * [x, y][i]) as i64);
                if let Some([a, b]) = anchors.nearest_grid(sample) {
                    let mut heading = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
                    if heading < 0. {
                        heading += 180.;
                    }
                    *votes.entry((heading * 1000.).round() as i32).or_default() += 1;
                }
            }
        }
    }
    votes
}

/// A bridge axis alone cannot determine which extreme starts the first
/// section. A guide heading of PI yields a 270° sweep, the opposite of the
/// 90° sweep produced by a heading of zero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Sweep {
    axis: BridgeDirection,
    reverse: bool,
}
impl Sweep {
    fn directed(angle: u32) -> Self {
        Self {
            axis: BridgeDirection(angle % 180_000),
            reverse: angle >= 180_000,
        }
    }

    fn from_axis(axis: BridgeDirection) -> Self {
        Self {
            axis,
            reverse: axis.0 < 90_000,
        }
    }
}

// PrintObject.cpp 3177–3259. Studio's Line::orientation retains the
// distinction between 0 and PI. It counts wrapped headings in the first
// window and averages the original angles before reducing modulo PI.
fn studio_sweep(votes: &Votes) -> Sweep {
    let mut best = 0;
    let mut sweep = Sweep::from_axis(BridgeDirection(0));
    for &center in votes.keys() {
        let mut count = 0;
        let mut sum = 0;
        for (&angle, &n) in votes {
            if (angle - center).abs() <= 18_000 || angle - center >= 162_000 {
                count += n;
                sum += i64::from(angle + 90_000) * n;
            }
        }
        if count > best {
            best = count;
            sweep = Sweep::directed(((sum + count / 2) / count) as u32);
        }
    }
    sweep
}

fn directions(
    votes: &Votes,
    directed: bool,
    area: &Regions,
    guides: &[Segment],
    pitch: i64,
) -> Result<Vec<Sweep>> {
    let mut ranked = vec![];
    for &center in votes.keys() {
        let (mut sum, mut score) = (0, 0);
        for (&angle, &count) in votes {
            let delta = (angle - center + 90_000).rem_euclid(180_000) - 90_000;
            if delta.abs() <= 18_000 {
                score += count;
                sum += i64::from(center + delta) * count;
            }
        }

        ranked.push((
            std::cmp::Reverse(score),
            BridgeDirection((sum / score + 90_000).rem_euclid(180_000) as u32),
        ));
    }
    ranked.sort();
    let Some(&(std::cmp::Reverse(best), axis)) = ranked.first() else {
        return Ok(vec![Sweep::from_axis(BridgeDirection::default())]);
    };
    if best * 2 > votes.values().sum::<i64>() {
        if !directed {
            return Ok(vec![Sweep::from_axis(axis)]);
        }
        let studio = studio_sweep(votes);
        // Studio averages directed headings before reducing modulo PI.
        // For nearly opposing votes the mean can run along the anchors.
        // Accept a shallow crossing only if a real interior strand spans
        // at least one full row pitch in the scan direction. A strand
        // coincident with an outside edge provides no such evidence.
        let delta = studio.axis.0.abs_diff(axis.0);
        if delta.min(180_000 - delta) > 90_000 - 18_000 {
            let frame = studio.axis.frame();
            let inside = super::grow(area, -1)?;
            let crosses = geometry::clip_segments(&inside, guides.iter().copied(), true)?
                .iter()
                .any(|&[a, b]| (frame.project(a)[1] - frame.project(b)[1]).abs() >= pitch);
            if !crosses {
                return Ok(vec![Sweep::from_axis(axis)]);
            }
        }
        return Ok(vec![studio]);
    }
    // A turn near a perimeter can collect more votes than any one strand.
    // Keep distinct candidate windows for a geometric tie-break.
    let mut result = vec![axis];
    for (_, dir) in ranked {
        if result.iter().all(|other| {
            let d = dir.0.abs_diff(other.0);
            d.min(180_000 - d) > 18_000
        }) {
            result.push(dir);
        }
    }
    Ok(result.into_iter().map(Sweep::from_axis).collect())
}

// PrintObject.cpp 3504–3526. A split between internal and sparse material
// can add a vertex along a sloped wall, even if the partition covers the
// entire interior. Keep that split through closing and the deep-area clip.
fn expansion_space(
    partition: &FillAreas,
    allowed: &FinePolygons,
    protected: &[crate::Ring],
    deep: &FinePolygons,
) -> Result<FinePolygons> {
    let Some(internal) = &partition.internal else {
        return allowed.intersection(deep);
    };
    FinePolygons::from_rings(partition.sparse.iter().chain(internal.iter()))
        .close()?
        .difference(&FinePolygons::new(protected))?
        .intersection(deep)
}

// PrintObject.cpp 3599–3607. Each expansion filters short edges
// and constructs corner joins from its own input.
fn clean(area: &FinePolygons, pitch: i64) -> Result<FinePolygons> {
    let d = pitch as f64;
    area.grow(-d)?.grow(d)?.grow(d)?.grow(-d)
}

// PrintObject.cpp 3583–3597, 3615. Test expanded candidates in
// encounter order. Grouping by angle here could give a later neighbour
// the priority of a distant island with the same direction.
fn first_collision(
    accepted: &[(Sweep, Regions)],
    mask: &FinePolygons,
    pitch: i64,
) -> Result<Option<Sweep>> {
    let near = mask.grow(3. * pitch as f64)?;
    for (sweep, area) in accepted {
        if !near.intersection(&FinePolygons::new(area))?.is_empty() {
            return Ok(Some(*sweep));
        }
    }
    Ok(None)
}

fn group_surfaces(accepted: Vec<(Sweep, Regions)>) -> Result<Surfaces> {
    let mut out: Surfaces = vec![];
    for (sweep, mask) in accepted {
        if let Some(s) = out
            .iter_mut()
            .find(|s| s.direction == sweep.axis && s.reverse_sweep == sweep.reverse)
        {
            s.area = Artifact::new(union(&s.area, &mask)?);
        } else {
            out.push(BridgeSurface {
                detail: None,
                area: Artifact::new(mask),
                direction: sweep.axis,
                reverse_sweep: sweep.reverse,
            });
        }
    }
    Ok(out)
}

#[derive(Default)]
struct Expanded {
    surfaces: Surfaces,
    guide_segments: usize,
    direction_samples: usize,
}
impl Expansion {
    fn surfaces(&self, inputs: &Inputs, history: &History) -> Result<Expanded> {
        let Some(internal) = &inputs.internal else {
            return Ok(Expanded::default());
        };
        let round = internal.round;
        let lower = &internal.lower;
        round.validate()?;
        let p = round.pitch_um;
        let c = &inputs.candidates;
        let deep_area = deep_fill(lower, history)?.grow(1.5 * p as f64)?;
        let unsupported = deep_area.grow(-4.5 * p as f64)?.into_regions()?;
        if unsupported.is_empty() {
            return Ok(Expanded::default());
        }
        let mut forbidden = c.protected.clone();
        // Studio removes earlier round spans from the deep core before
        // growing its banks. The overlap at the edge provides a landing
        // on the preceding span. Projected skins lack a separate bank.
        if inputs.fill.internal.is_none() {
            for mask in history {
                forbidden.extend(mask.iter().cloned())
            }
        }
        let allowed = geometry::difference(&c.interior, &geometry::normalize(&forbidden)?)?;
        let fill = FinePolygons::new(&allowed);
        let space = expansion_space(&inputs.fill, &fill, &forbidden, &deep_area)?;
        let fine_bank = space.grow(-(p as f64))?.grid();
        let bank = fine_bank.polygons().into_regions()?;
        let mut expansion = space;
        // Studio keeps the 1.5-pitch expansion through the final clip.
        // Clipping back to the previous sparse mask would cut off the bank
        // at its unsupported side.
        let projected;
        let printable = if inputs.fill.internal.is_some() {
            &fill
        } else {
            // Projected skins have no separate buried area. An extension
            // there may replace an exposed surface on a stair step.
            projected = FinePolygons::new(&geometry::intersection(
                &allowed,
                &lower.at(-1).unwrap().sparse,
            )?);
            &projected
        };
        let anchors = guides::clip(&bank, &internal.guides.chains)?;
        let forced = BridgeDirection::override_angle(inputs.angle)?;
        let mut order: Vec<_> = c.internal.iter().map(|s| (bounds(s), s)).collect();
        order.sort_by_key(|(bb, _)| bb[0]);
        if order.len() > 2 {
            let origin = order[0].0[1];
            order[1..].sort_by_key(|(bb, _)| {
                (bb[0][0] - origin[0]).pow(2) + (bb[0][1] - origin[1]).pow(2)
            });
        }
        // Nearest-guide queries share one local index across the layer.
        // Without sparse guides the limiting contour is island-specific.
        let index = if forced.is_some() || anchors.is_empty() {
            None
        } else {
            // The higher precision index changes votes only. The original
            // finite lines still constrain expansion and actual landings.
            let fine = internal
                .turns
                .as_ref()
                .map(|turns| guides::angle_index(&fine_bank, &internal.guides.chains, turns))
                .transpose()?
                .flatten();
            Some(fine.unwrap_or_else(|| index::Index::from_um(&anchors)))
        };
        let mut accepted = Vec::new();
        let mut direction_samples = 0;
        let boundary = super::grow(&c.interior, 13 * p / 10)?;
        // The outer boundary and clipped infill guides are common to every
        // seed. Each island contributes a separate fine limiting contour.
        let supports: Vec<_> = edges(&boundary).chain(anchors.iter().copied()).collect();
        let mut taken = vec![];
        for (_, seed) in order {
            let mut body = vec![];
            let expanded_seed = FinePolygons::new(seed)
                .grow(p as f64)?
                .intersection(&deep_area)?
                .into_regions()?;
            for island in geometry::components(&expanded_seed) {
                if !geometry::intersection(&island, &unsupported)?.is_empty() {
                    body.extend(island)
                }
            }
            if body.is_empty() {
                continue;
            }
            // Direction ranking uses the projected edges. The strict exterior
            // test in construct must retain the original limit vertices.
            let limit_mask = FinePolygons::new(&body).union(&expansion)?.grid();
            let limits = limit_mask.polygons().into_regions()?;
            let mut lines: Vec<_> = edges(&boundary).chain(edges(&limits)).collect();

            let choices = if let Some(axis) = forced {
                vec![Sweep {
                    axis,
                    reverse: inputs.angle == 180,
                }]
            } else {
                let boundary;
                let reference = match &index {
                    Some(index) => index,
                    None => {
                        boundary = index::Index::from_um(&lines);
                        &boundary
                    }
                };
                let directed = inputs.fill.internal.is_some();
                let votes = if directed {
                    samples(&geometry::scan_contours(&body)?, reference)
                } else {
                    samples(&body, reference)
                };
                direction_samples += votes.values().sum::<i64>() as usize;
                directions(&votes, directed, &body, &anchors, p)?
            };
            lines.extend_from_slice(&anchors);
            let mut sweep = trace::choose(&body, &lines, round, &choices)?;
            let construct = |sweep| trace::construct(&body, &supports, &limit_mask, round, sweep);
            let mut mask = construct(sweep)?;
            if let Some(previous) = first_collision(&accepted, &mask, p)?
                && previous != sweep
            {
                sweep = previous;
                mask = construct(sweep)?;
            }
            let mask = clean(&mask, p)?
                .intersection(&limit_mask.polygons())?
                .intersection(&fill)?;
            let mask = clean(&mask, p)?
                .intersection(printable)?
                .difference(&FinePolygons::new(&taken))?
                .into_regions()?;
            if mask.is_empty() {
                continue;
            }
            expansion = expansion.difference(&FinePolygons::new(&mask))?;
            taken = union(&taken, &mask)?;
            accepted.push((sweep, mask));
        }
        Ok(Expanded {
            surfaces: group_surfaces(accepted)?,
            guide_segments: anchors.len(),
            direction_samples,
        })
    }
}

impl Stage for Expansion {
    type Input = (Artifact<Inputs>, Artifact<History>);
    type Output = BridgeAreas;
    const NAME: &'static str = "Bridge areas";
    const VERSION: u32 = 12;
    fn settings(&self) -> String {
        format!("Per-island anchors · {} lower bridge layers", self.history)
    }
    fn run(&self, (inputs, history): &Self::Input) -> Result<BridgeAreas> {
        let air = &inputs.candidates.external;
        let external = Artifact::new(footprint(air)?);
        let external_surfaces = match BridgeDirection::override_angle(inputs.angle)? {
            Some(direction) if !external.is_empty() => Artifact::new(vec![BridgeSurface {
                detail: None,
                area: external.clone(),
                direction,
                reverse_sweep: inputs.angle == 180,
            }]),
            _ => air.clone(),
        };
        let expanded = self.surfaces(inputs, history)?;
        let internal_surfaces = Artifact::new(expanded.surfaces);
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
        let cutters = (!internal.is_empty())
            .then(|| (FinePolygons::new(&external), FinePolygons::new(&internal)));
        let subtract = |area: &Regions, air: &FinePolygons, span: &FinePolygons| {
            FinePolygons::new(area).difference(air)?.difference(span)
        };
        let residual = |area: &Artifact<Regions>| {
            if (internal.is_empty() && external.is_empty()) || area.is_empty() {
                return Ok(area.clone());
            }
            let Some((air, span)) = &cutters else {
                return Ok(Artifact::new(geometry::difference(area, &external)?));
            };
            let rest = subtract(area, air, span)?;
            Ok::<_, String>(Artifact::new(rest.into_regions()?))
        };
        // Fill.cpp tests 0.1 µm of overlap. A triangular remnant of
        // this difference can disappear from the 1 µm raster mask.
        let (sparse, sparse_contact) = match &cutters {
            Some((air, span)) if !inputs.fill.sparse.is_empty() => {
                let left = subtract(&inputs.fill.sparse, air, span)?.grid();
                (
                    Artifact::new(left.polygons().into_regions()?),
                    Some(Artifact::new(left)),
                )
            }
            _ => (residual(&inputs.fill.sparse)?, None),
        };
        Ok(BridgeAreas {
            sparse_contact,
            guide_segments: expanded.guide_segments,
            direction_samples: expanded.direction_samples,
            sparse,
            solid: inputs
                .fill
                .internal
                .as_ref()
                .map(residual)
                .transpose()?
                .unwrap_or_default(),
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
            + out.sparse_contact.as_ref().map_or(0, |r| r.bytes())
            + [
                &out.sparse,
                &out.top,
                &out.bottom,
                &out.solid,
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
    fn votes(area: &Regions, anchors: &[Segment], directed: bool) -> Vec<BridgeDirection> {
        directions(
            &samples(area, &index::Index::from_um(anchors)),
            directed,
            area,
            anchors,
            450,
        )
        .unwrap()
        .into_iter()
        .map(|s| s.axis)
        .collect()
    }

    #[test]
    fn first_colliding_seed_wins_before_equal_directions_are_grouped() {
        let rect = |x, y, h| vec![vec![[x, y], [x + 2000, y], [x + 2000, y + h], [x, y + h]]];
        let a = Sweep::directed(0);
        let b = Sweep::directed(90_000);
        // A1, B and A2 are mutually outside the three-pitch search.
        // X is 1 mm from B and A2 but 7 mm from A1.
        let mut seeds = vec![
            (a, rect(0, 0, 2000)),
            (b, rect(6000, 0, 2000)),
            (a, rect(6000, 4000, 2000)),
        ];
        let x = FinePolygons::new(&rect(9000, 1100, 3800));
        assert_eq!(first_collision(&seeds, &x, 300).unwrap(), None);
        assert_eq!(first_collision(&seeds, &x, 450).unwrap(), Some(b));
        seeds.swap(1, 2);
        assert_eq!(first_collision(&seeds, &x, 450).unwrap(), Some(a));
        let grouped = group_surfaces(seeds).unwrap();
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].area.len(), 2);
    }

    #[test]
    fn vote_follows_strands_across_axis_wrap_and_ignores_distant_lines() {
        let area = vec![vec![[0, 0], [10000, 0], [10000, 10000], [0, 10000]]];
        let anchors = [[[0, 0], [10000, 10000]], [[-40000, 0], [-40000, 10000]]];
        assert_eq!(votes(&area, &anchors, false)[0], BridgeDirection(135000));
        let anchors = [[[0, 0], [10000, 100]], [[10000, 9900], [0, 10000]]];
        let axis = votes(&area, &anchors, false)[0];
        assert!(axis.0.abs_diff(90000) < 600);
        assert_eq!(axis, votes(&area, &[anchors[1], anchors[0]], false)[0]);
    }

    #[test]
    fn clipped_guides_keep_the_heading_used_for_studio_direction_votes() {
        let bank = vec![vec![[0, 0], [5000, 0], [5000, 4000], [0, 4000]]];
        let edges = [[[-100, 1000], [6000, 1000]], [[6000, 3000], [-100, 3000]]];
        let mut guides = geometry::clip_guides(&bank, &edges.map(|e| e.to_vec())).unwrap();
        guides.sort_unstable_by_key(|s| s[0][1]);
        assert_eq!(
            guides,
            [[[0, 1000], [5000, 1000]], [[5000, 3000], [0, 3000]]]
        );
        // Both horizontal headings are in the winning window. Average
        // their original angles before taking the perpendicular modulo PI.
        assert_eq!(
            studio_sweep(&[(0, 2), (180_000, 1)].into()).axis,
            BridgeDirection(150_000)
        );
        assert_eq!(
            studio_sweep(&[(90_000, 3), (20_000, 1)].into()).axis,
            BridgeDirection(0)
        );
    }

    #[test]
    fn opposite_horizontal_guides_start_the_trace_at_opposite_extremes() {
        let area = vec![vec![[0, 0], [4000, 0], [4000, 3000], [0, 3000]]];
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        let trace = |guide: Segment| {
            let headings = samples(&area, &index::Index::from_um(&[guide]));
            let choices = directions(&headings, true, &area, &[guide], line.pitch_um).unwrap();
            let sweep = trace::choose(&area, &[guide], line, &choices).unwrap();
            let mask = trace::construct(&area, &[guide], &Default::default(), line, sweep)
                .unwrap()
                .into_regions()
                .unwrap();
            let [[left, _], [right, _]] = bounds(&mask);
            (sweep, left, right)
        };
        let a = [0, 1500];
        let b = [4000, 1500];
        // The last section has no trailing half-pitch. A directed vote
        // changes both ends of a non-integral span, even on the same axis.
        assert_eq!(trace([a, b]), (Sweep::directed(90_000), 225, 3600));
        assert_eq!(trace([b, a]), (Sweep::directed(270_000), 400, 3775));
    }

    #[test]
    fn opposing_guides_cannot_turn_the_bridge_parallel_to_its_anchors() {
        let area = vec![vec![[0, 0], [4000, 0], [4000, 5000], [0, 5000]]];
        let guides = [[[0, 0], [4000, 0]], [[4000, 5000], [0, 5000]]];
        // The last edge isn't sampled. Even a one-sample imbalance
        // between the two opposing headings must not flip the axis.
        for pair in [guides, [guides[1], guides[0]]] {
            assert_eq!(
                samples(&area, &index::Index::from_um(&pair)),
                [(0, 4), (180_000, 3)].into()
            );
            assert_eq!(votes(&area, &pair, true), [BridgeDirection(90_000)]);
        }
    }

    #[test]
    fn a_shallow_vote_must_cross_a_full_pitch_on_an_interior_guide() {
        let area = vec![vec![[0, 0], [6000, 0], [6000, 3000], [0, 3000]]];
        let axis = |votes, segment| {
            directions(&votes, true, &area, &[segment], 450)
                .unwrap()
                .into_iter()
                .map(|s| s.axis)
                .collect::<Vec<_>>()
        };
        let shallow = || [(0, 4), (180_000, 5)].into();
        let interior = [[1000, 1500], [5000, 1500]];
        assert_eq!(axis(shallow(), interior), [BridgeDirection(10_000)]);
        // The same nearest heading on a short strand, a tangent or a
        // line in a void does not establish a viable crossing.
        for segment in [
            [[1000, 1500], [3000, 1500]],
            [[0, 3000], [6000, 3000]],
            [[0, 3200], [6000, 3200]],
        ] {
            assert_eq!(axis(shallow(), segment), [BridgeDirection(90_000)]);
        }
        assert_eq!(
            axis([(0, 4), (180_000, 4)].into(), interior),
            [BridgeDirection(90_000)]
        );
    }

    #[test]
    fn competing_anchor_directions_prefer_a_shorter_fully_supported_span() {
        let area = vec![vec![[0, 0], [12000, 0], [12000, 3000], [0, 3000]]];
        let boundaries = vec![vec![
            [-500, -500],
            [12500, -500],
            [12500, 3500],
            [-500, 3500],
        ]];
        let anchors: Vec<_> = edges(&boundaries).collect();
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        let axes = [BridgeDirection(0), BridgeDirection(90_000)].map(Sweep::from_axis);
        assert_eq!(
            trace::choose(&area, &anchors, line, &axes).unwrap(),
            axes[1]
        );
        assert_eq!(
            trace::choose(&area, &anchors, line, &axes[..1]).unwrap(),
            axes[0]
        );
        let ends = [anchors[1], anchors[3]];
        assert_eq!(trace::choose(&area, &ends, line, &axes).unwrap(), axes[0]);
    }

    #[test]
    fn trace_uses_the_nearest_strictly_exterior_anchor_before_rounding() {
        let area = vec![vec![[1000, 0], [6000, 0], [6000, 4500], [1000, 4500]]];
        // At the first scan the sloped strand is just 0.1 µm outside.
        // On a whole-µm grid it would be skipped in favour of x=500.
        let anchors = [
            [[500, 0], [500, 4500]],
            [[1000, 0], [999, 4500]],
            [[6500, 0], [6500, 4500]],
        ];
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        let mask = trace::construct(
            &area,
            &anchors,
            &Default::default(),
            line,
            Sweep::from_axis(BridgeDirection(0)),
        )
        .unwrap()
        .into_regions()
        .unwrap();
        let [[left, _], [right, _]] = bounds(&mask);
        assert_eq!((left, right), (599, 6900));
    }

    #[test]
    fn a_split_on_a_shared_slope_is_not_an_exterior_anchor() {
        let area = vec![vec![[0, 0], [1000, 0], [1001, 1000], [0, 1000]]];
        let bank = vec![vec![[900, 0], [1500, 0], [1500, 800], [900, 800]]];
        let limits = FinePolygons::new(&area)
            .union(&FinePolygons::new(&bank))
            .unwrap()
            .grid();
        let wall = [[[2000, 0], [2000, 1000]]];
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        // At y=450 the bank extends to x=1500. At y=900 the split
        // (1000.8, 800) lies on the same slope as the original body.
        // Rounding it to x=1001 would introduce a false exterior stop
        // 0.1 µm beyond the section, hiding the real wall at x=2000.
        let mask = trace::construct(
            &area,
            &wall,
            &limits,
            line,
            Sweep::from_axis(BridgeDirection(0)),
        )
        .unwrap()
        .into_regions()
        .unwrap();
        assert_eq!(bounds(&mask)[1], [2400, 900]);
    }

    #[test]
    fn trace_reaches_first_exterior_anchor_plus_one_bead_width() {
        let area = vec![vec![[1000, 0], [6000, 0], [6000, 5000], [1000, 5000]]];
        let anchors = [0, 500, 2500, 6500, 9000].map(|x| [[x, -100], [x, 5100]]);
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        let out = trace::construct(
            &area,
            &anchors,
            &Default::default(),
            line,
            Sweep::from_axis(BridgeDirection(0)),
        )
        .unwrap();
        let [[lo, low], [hi, _]] = bounds(&out.into_regions().unwrap());
        assert_eq!((lo, hi), (100, 6900));
        assert_eq!(low, 225, "a boundary tangent is not an interior section");
    }

    #[test]
    fn a_sloped_bank_keeps_the_vertex_where_solid_meets_sparse() {
        let interior = vec![vec![[0, 0], [5000, 0], [5001, 5000], [0, 5000]]];
        let whole = FinePolygons::new(&interior);
        let mut partition = FillAreas {
            sparse: Artifact::new(vec![vec![[0, 0], [5000, 0], [5000, 2500], [0, 2500]]]),
            internal: Some(Artifact::new(vec![vec![
                [0, 2500],
                [5000, 2500],
                [5001, 5000],
                [0, 5000],
            ]])),
            top: Artifact::default(),
            bottom: Artifact::default(),
        };
        // At the split the edge is half a micrometre inside the original
        // bank. Its loss can change contact with the next layer's shell.
        let space = expansion_space(&partition, &whole, &[], &whole).unwrap();
        assert!(!whole.difference(&space).unwrap().is_empty());
        assert!(space.difference(&whole).unwrap().is_empty());

        partition.internal = None;
        let projected = expansion_space(&partition, &whole, &[], &whole).unwrap();
        assert!(whole.difference(&projected).unwrap().is_empty());
    }

    #[test]
    fn only_air_banks_in_sparse_material_survive_in_the_bounded_history() {
        let area = |lo, hi| Artifact::new(vec![vec![[lo, 0], [hi, 0], [hi, 3000], [lo, 3000]]]);
        let step = Expansion { history: 2 };
        let inputs = Inputs {
            candidates: Artifact::new(BridgeCandidates {
                external: Artifact::new(vec![BridgeSurface {
                    detail: None,
                    area: area(0, 4000),
                    direction: BridgeDirection(0),
                    reverse_sweep: false,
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
