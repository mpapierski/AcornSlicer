// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill
//! (PrintObject.cpp 3146–3705). See the parent module for attribution.
mod bank;
mod guides;
pub use guides::DirectionGuides;
mod index;
mod ownership;
mod trace;
mod votes;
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
use votes::{Votes, samples};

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
    // Only the result of the spacing comparison can affect ownership.
    wins_equal_angle: bool,
    lower: Artifact<Window<FillAreas>>,
    guides: Artifact<ConnectedInfill>,
    detail: Option<GuideDetail>,
    classic: Option<Artifact<geometry::FineRegions>>,
}
#[derive(Clone, Hash)]
enum GuideDetail {
    Corners(Artifact<geometry::FineRegions>),
    Grid {
        chains: Artifact<Regions>,
        on_lattice: bool,
    },
}
type History = Vec<Artifact<Regions>>;

pub(super) fn direction_guides(
    pass: &crate::connect::SparseLines,
    grid: Option<&LayerPort<crate::connect::SparseGrid>>,
) -> Option<LayerPort<DirectionGuides>> {
    let contours = pass.contours.as_ref()?;
    let inputs = contours.zip(&pass.connected).zip(grid?);
    Some(
        inputs
            .derive("Guide intersections", |(source, grid)| {
                let (contours, paths) = &**source;
                (!paths.chains.is_empty()).then(|| (contours.clone(), paths.clone(), **grid))
            })
            .map(guides::Project),
    )
}

pub(super) fn build(
    opts: &Detection,
    candidates: &LayerPort<BridgeCandidates>,
    pass: &crate::connect::SparseLines,
    direction: Option<&LayerPort<DirectionGuides>>,
    partition: &LayerPort<FillAreas>,
    round: Line,
) -> LayerPort<BridgeAreas> {
    // Layer-to-layer distances above the bed use the normal layer height.
    // Studio applies the 90% height factor again when gathering sparse fill.
    let depth = |percent| round.width_um * percent / (100 * i64::from(opts.layer_um));
    let angle = opts.settings.angle_degrees;
    let wins_equal_angle = ownership::wins_equal_angle(opts);
    let lower = partition
        .window(-(depth(81).max(1) as i32)..=-1, Boundary::Empty)
        .unwrap();
    // Both fixed and automatic sweeps need the position of a straight
    // guide. Recovered corners alone are useful only for the angle vote.
    let detail = if let Some(paths) = direction {
        paths.derive("Guide lattice", move |paths| {
            (!paths.chains.is_empty() && (angle == 0 || paths.on_lattice)).then(|| {
                GuideDetail::Grid {
                    chains: paths.chains.clone(),
                    on_lattice: paths.on_lattice,
                }
            })
        })
    } else if let Some(c) = pass.contours.as_ref().filter(|_| angle == 0) {
        c.derive("Guide turns", |c| {
            Some(GuideDetail::Corners(c.inner.clone()))
        })
    } else {
        pass.connected.derive("Straight guides", |_| None)
    };
    let guides = pass
        .connected
        .zip(&detail)
        .window(-1..=-1, Boundary::Empty)
        .unwrap();
    let bank = if let Some(classic) = opts
        .classic
        .as_ref()
        .filter(|_| angle == 0 && opts.guide_grid.is_some())
    {
        candidates
            .zip(classic)
            .derive("Bridge vote boundary", |(c, outline)| {
                (!c.internal.is_empty()).then(|| outline.clone())
            })
    } else {
        candidates.derive("No vote boundary", |_| None)
    };
    candidates
        .zip(partition)
        .zip(&lower.zip(&guides))
        .zip(&bank)
        .derive("Bridge expansion inputs", move |(layers, bank)| {
            let (now, below) = &**layers;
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
                    wins_equal_angle: wins_equal_angle
                        && now.1.internal.is_some()
                        && !now.0.external.is_empty(),
                    lower: below.0.clone(),
                    guides: guides.0.clone(),
                    classic: bank
                        .as_ref()
                        .filter(|source| {
                            matches!(
                                guides.1.as_ref(),
                                Some(GuideDetail::Grid {
                                    on_lattice: true,
                                    ..
                                })
                            ) && now.1.internal.as_ref().is_some_and(|solid| {
                                source.working_rings().len() == now.1.sparse.len() + solid.len()
                            })
                        })
                        .cloned(),
                    detail: guides
                        .1
                        .as_ref()
                        .filter(|d| {
                            now.1.internal.is_some()
                                && match d {
                                    GuideDetail::Corners(_) => guides.0.turns > 0,
                                    GuideDetail::Grid { .. } => !guides.0.chains.is_empty(),
                                }
                        })
                        .cloned(),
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

/// A bridge axis alone cannot determine which extreme starts the first
/// section. A guide heading of PI yields a 270° sweep, the opposite of the
/// 90° sweep produced by a heading of zero.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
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

fn directions(
    samples: &Votes,
    directed: bool,
    area: &Regions,
    guides: &[Segment],
    pitch: i64,
) -> Result<Vec<Sweep>> {
    let votes = samples.headings();
    let mut ranked = vec![];
    for &center in votes.keys() {
        let (mut sum, mut score) = (0, 0);
        for (&angle, &count) in &votes {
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
        return Ok(vec![if directed {
            samples.sweep()
        } else {
            Sweep::from_axis(BridgeDirection::default())
        }]);
    };
    if best * 2 > votes.values().sum::<i64>() {
        if !directed {
            return Ok(vec![Sweep::from_axis(axis)]);
        }
        let studio = samples.sweep();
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

// The bank requested from the lower layer can extend beyond the material
// this group is allowed to print. Only keep the cuts *after* clipping to
// printable fill and removing earlier groups. Preserve directed sweeps.
#[derive(Default)]
struct RowClips(std::collections::BTreeMap<Sweep, Vec<geometry::FineRegions>>);

impl RowClips {
    fn attach(mut self, surfaces: Artifact<Surfaces>) -> Result<Artifact<Surfaces>> {
        if self.0.is_empty() {
            return Ok(surfaces);
        }
        let mut out = (*surfaces).clone();
        for surface in &mut out {
            let sweep = Sweep {
                axis: surface.direction,
                reverse: surface.reverse_sweep,
            };
            let Some(parts) = self.0.remove(&sweep) else {
                continue;
            };
            // Fill.cpp can reassign an air bank after expansion. Require
            // the same whole islands and holes in the final group. A
            // collapsed hole or merged component also invalidates the lift.
            let source = geometry::FineRegions::combine(parts);
            let detail = source.scan()?.grid();
            if detail.working_rings().len() == source.working_rings().len()
                && let Some((kept, rest)) = detail.partition_components(&surface.area)?
                && rest.is_empty()
            {
                surface.detail = Some(Artifact::new(kept));
            }
        }
        Ok(Artifact::new(out))
    }
}

#[derive(Default)]
struct Expanded {
    surfaces: Surfaces,
    clips: RowClips,
    spans: Vec<(Sweep, geometry::FineRegions)>,
    guide_segments: usize,
    direction_samples: usize,
    fine_direction_samples: usize,
}
impl Expansion {
    fn surfaces(&self, inputs: &Inputs, history: &History, air: &Regions) -> Result<Expanded> {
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
        // PrintObject.cpp 3522–3526, 3599–3607. The expanded candidate
        // can reach into an air bridge's bank. Top skin is excluded now.
        // Resolving all other ownership here would also shorten the rim
        // that the candidate requests on the layer below.
        let support_domain = inputs
            .fill
            .internal
            .as_ref()
            .map(|_| {
                Ok::<_, String>((
                    FinePolygons::new(&c.interior).miter_close()?,
                    FinePolygons::new(&inputs.fill.top),
                ))
            })
            .transpose()?;
        let space = expansion_space(&inputs.fill, &fill, &forbidden, &deep_area)?;
        let fine_bank = space.grow(-(p as f64))?.grid();
        let bank = fine_bank.polygons().into_regions()?;
        let mut expansion = space;
        // Studio keeps the 1.5-pitch expansion through the final clip.
        // Clipping back to the previous sparse mask would cut off the bank
        // at its unsupported side.
        let projected;
        let printable = if inputs.fill.internal.is_some() {
            if air.is_empty() || inputs.fill.sparse.is_empty() {
                &fill
            } else {
                projected = ownership::reserve_sparse(&fill, air)?;
                &projected
            }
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
        let mut paired = None;
        let index = if forced.is_some() || anchors.is_empty() {
            None
        } else {
            // Changing only one operand of a nearest-guide query can
            // change its winner. Keep the existing index for any island
            // without a matching working-grid contour, bank and walk.
            if let (Some(source), Some(detail)) = (&internal.classic, &internal.detail)
                && let Some(restored) =
                    bank::for_vote(source, &inputs.fill, &forbidden, &deep_area, p)?
            {
                paired = guides::angle_index(&restored, &internal.guides, detail)?;
            }
            let fine = internal
                .detail
                .as_ref()
                .map(|detail| guides::angle_index(&fine_bank, &internal.guides, detail))
                .transpose()?
                .flatten();
            Some(fine.unwrap_or_else(|| index::Index::from_um(&anchors)))
        };
        let mut accepted = Vec::new();
        let mut spans = Vec::new();
        let mut clips = RowClips::default();
        let mut direction_samples = 0;
        let mut fine_direction_samples = 0;
        let boundary = super::grow(&c.interior, 13 * p / 10)?;
        // The outer boundary and clipped infill guides are common to every
        // seed. Each island contributes a separate fine limiting contour.
        let mut supports =
            trace::Supports::for_bank(&fine_bank, &anchors, internal.detail.as_ref())?;
        let guide_segments = supports.len();
        supports.extend_um(edges(&boundary));
        let mut taken = vec![];
        for (_, seed) in order {
            let mut body = vec![];
            let expanded = FinePolygons::new(seed)
                .grow(p as f64)?
                .intersection(&deep_area)?;
            let expanded_seed = expanded.projected_regions()?;
            for island in geometry::components(&expanded_seed) {
                if !geometry::intersection(&island, &unsupported)?.is_empty() {
                    body.extend(island)
                }
            }
            if body.is_empty() {
                continue;
            }
            // The strict exterior test in construct retains the original
            // limit vertices, independent of automatic direction sampling.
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
                let votes = if !directed {
                    samples(&body, reference)
                } else if let Some(paired) = &paired
                    && let Some(detail) = expanded.grid().whole_components(&body)?
                {
                    let votes = votes::expanded(&detail, paired)?;
                    fine_direction_samples += votes.count();
                    votes
                } else {
                    samples(&geometry::scan_expolygon_contours(&body)?, reference)
                };
                direction_samples += votes.count();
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
            let limited = clean(&mask, p)?.intersection(&limit_mask.polygons())?;
            let span = match &support_domain {
                Some((total, top)) => {
                    let span = clean(&limited.intersection(total)?.difference(top)?, p)?.grid();
                    let area = span.polygons();
                    if !span.is_empty() {
                        spans.push((sweep, span));
                    }
                    area
                }
                None => clean(&limited.intersection(&fill)?, p)?,
            };
            let cut = span
                .intersection(printable)?
                .difference(&FinePolygons::new(&taken))?;
            let mask = cut.projected_regions()?;
            if mask.is_empty() {
                continue;
            }
            if support_domain.is_some() {
                clips.0.entry(sweep).or_default().push(cut.grid());
            }
            expansion = expansion.difference(&FinePolygons::new(&mask))?;
            taken = union(&taken, &mask)?;
            accepted.push((sweep, mask));
        }
        Ok(Expanded {
            surfaces: group_surfaces(accepted)?,
            clips,
            spans,
            guide_segments,
            direction_samples,
            fine_direction_samples,
        })
    }
}

impl Stage for Expansion {
    type Input = (Artifact<Inputs>, Artifact<History>);
    type Output = BridgeAreas;
    const NAME: &'static str = "Bridge areas";
    const VERSION: u32 = 23;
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
        let expanded = self.surfaces(inputs, history, &external)?;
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
        // Fill.cpp resolves overlaps after PrintObject has cut the other
        // roles and established support. Reassigning an anchor within that
        // union must not alter history, the residual or the next rim.
        let solid = inputs
            .fill
            .internal
            .as_ref()
            .map(residual)
            .transpose()?
            .unwrap_or_default();
        let top = residual(&inputs.fill.top)?;
        let bottom = residual(&inputs.fill.bottom)?;
        let internal_cut = internal.clone();
        let mut groups = ownership::Groups {
            internal,
            external,
            internal_surfaces,
            external_surfaces,
        };
        if let (Some(body), Some(job)) = (&inputs.fill.internal, &inputs.internal) {
            groups.assign(&expanded.spans, body, job.wins_equal_angle)?;
        }
        // Projected skins lack a separate bank. Their support edge
        // continues to follow the clipped printable footprint.
        let rim_spans = if inputs.fill.internal.is_none() && !groups.internal.is_empty() {
            vec![geometry::FineRegions::from_regions(&groups.internal)]
        } else {
            expanded.spans.into_iter().map(|(_, span)| span).collect()
        };
        Ok(BridgeAreas {
            sparse_contact,
            guide_segments: expanded.guide_segments,
            direction_samples: expanded.direction_samples,
            fine_direction_samples: expanded.fine_direction_samples,
            sparse,
            solid,
            top,
            bottom,
            landings: inputs.candidates.landings.clone(),
            rim_spans: Artifact::new(rim_spans),
            internal_cut,
            internal: groups.internal,
            external: groups.external,
            internal_surfaces: expanded.clips.attach(groups.internal_surfaces)?,
            external_surfaces: groups.external_surfaces,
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
            + surface_bytes(&out.external_surfaces)
            + if out.internal.fingerprint() == out.internal_cut.fingerprint() {
                0
            } else {
                Normalize::bytes(&out.internal_cut)
            }
            + out.rim_spans.capacity() * size_of::<geometry::FineRegions>()
            + out
                .rim_spans
                .iter()
                .map(geometry::FineRegions::bytes)
                .sum::<usize>()
            + out.history.capacity() * size_of::<Artifact<Regions>>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(x: i64) -> Regions {
        vec![vec![[x, 0], [x + 6000, 0], [x + 6000, 2252], [x, 2252]]]
    }

    #[test]
    fn row_masks_require_complete_islands_and_the_original_directed_sweep() {
        let forward = Sweep::directed(0);
        let reverse = Sweep::directed(180_000);
        let left = FinePolygons::new(&span(0));
        let right = FinePolygons::new(&span(8000));
        let attach = |parts, sweep, area| {
            let clips = RowClips([(forward, parts)].into());
            let groups = group_surfaces(vec![(sweep, area)]).unwrap();
            clips.attach(Artifact::new(groups)).unwrap()[0]
                .detail
                .clone()
        };
        let both = || {
            vec![
                left.grow(0.1).unwrap().grid(),
                right.grow(0.1).unwrap().grid(),
            ]
        };
        let area = union(&span(0), &span(8000)).unwrap();
        let kept = attach(both(), forward, area.clone()).unwrap();
        assert_eq!(kept.components().count(), 2);
        assert!(attach(both(), reverse, area).is_none());
        assert!(attach(both(), forward, span(0)).is_none());
        // A bank gained from a lower-priority air group changes the mask.
        let gained = left.grow(50.).unwrap().into_regions().unwrap();
        assert!(attach(vec![left.grid()], forward, gained).is_none());
        // This hole disappears on the object grid. Never fit a second
        // topology to the same printable area.
        let pin = FinePolygons::new(&[vec![[20, 20], [22, 20], [22, 22], [20, 22]]]);
        let cut = FinePolygons::new(&span(0))
            .difference(&pin.grow(-0.75).unwrap())
            .unwrap()
            .grid();
        assert_eq!(cut.working_rings().len(), 2);
        assert_eq!(cut.polygons().into_regions().unwrap(), span(0));
        assert!(attach(vec![cut], forward, span(0)).is_none());
    }

    #[test]
    fn clipped_span_edits_refit_rows_and_undo_reuses_the_previous_fit() {
        use super::super::SpanLines;
        use pipeline::{Engine, Port};
        use std::sync::atomic::AtomicBool;

        let engine = Engine::new(1 << 20);
        let axis = Sweep::directed(0);
        let area = Artifact::new(span(0));
        let groups = Artifact::new(group_surfaces(vec![(axis, span(0))]).unwrap());
        for (margin, width_nm, misses) in [(0., 400_390, 1), (0.25, 400_490, 1), (0., 400_390, 0)] {
            let cut = FinePolygons::new(&area).grow(margin).unwrap().grid();
            let clips = RowClips([(axis, vec![cut])].into());
            let surfaces = clips.attach(groups.clone()).unwrap();
            assert_eq!(surfaces[0].area.fingerprint(), area.fingerprint());
            let input = Port::source(
                "Bridge areas",
                Artifact::new(BridgeAreas {
                    internal: area.clone(),
                    internal_surfaces: surfaces,
                    ..Default::default()
                }),
            );
            let rows = input
                .select("Internal directions", |a| &a.internal_surfaces)
                .zip(&input.select("Internal span", |a| &a.internal))
                .then(SpanLines(Line {
                    width_um: 400,
                    pitch_um: 450,
                }));
            let run = engine.evaluate(&rows, &AtomicBool::new(false)).unwrap();
            assert_eq!(run.stats(&rows.node).computed, misses);
            assert_eq!((run.value.fine_islands(), run.value.lines()), (1, 5));
            let path = run.value.connect(&area, 0, |_, _| true).unwrap();
            assert_eq!(path.fits.len(), 1);
            assert_eq!(path.fits[0].width_nm, width_nm);
            // Studio's nominal 22.5 + 202.5 µm offsets give x=5775.
            // The projected inset would be tangent to the lower strand.
            let support = [[5351, 0], [5351, 2252]];
            let points = &path.lines.paths[0].points;
            let turn = *points.iter().find(|p| p[0] == 5775).unwrap();
            assert!(geometry::point_in_capsule(turn, support, 400 + 450));
            assert!(!geometry::point_in_capsule(
                [5776, turn[1]],
                support,
                400 + 450
            ));
        }
    }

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
    fn vote_contours_open_at_the_flat_minimum_of_a_hole() {
        let outer = vec![[0, 0], [12000, 0], [12000, 12000], [0, 12000]];
        let hole = vec![[2000, 2000], [2000, 8000], [10500, 8000], [10500, 2000]];
        let mut rings = [outer, hole.clone()];
        let anchors = index::Index::from_um(&[[[0, 0], [12000, 0]]]);
        for _ in 0..hole.len() {
            let scan = geometry::scan_expolygon_contours(&rings).unwrap();
            assert_eq!(scan[0], [[12000, 12000], [0, 12000], [0, 0], [12000, 0]]);
            assert_eq!(scan[1], hole);
            // Three 12 mm outer edges and the 6, 8.5 and 6 mm hole
            // edges. Skipping a vertical edge instead adds one vote.
            assert_eq!(samples(&scan, &anchors).count(), 3 * 7 + 4 + 5 + 4);
            rings[1].rotate_left(1);
        }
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
        // Six samples on each 10 mm edge include the exact midpoint
        // between the two guides. Studio's tie follows the input order.
        let reversed = [anchors[1], anchors[0]];
        for (pair, counts) in [(anchors, [9, 9]), (reversed, [10, 8])] {
            let hits = samples(&area, &index::Index::from_um(&pair));
            assert_eq!(hits.headings().into_values().collect::<Vec<_>>(), counts);
        }
        // Move off the tie. Both orders must now give the same axis.
        let area = vec![vec![[0, 0], [10000, 0], [10000, 9999], [0, 9999]]];
        let axis = votes(&area, &anchors, false)[0];
        assert!(axis.0.abs_diff(90000) < 600);
        assert_eq!(axis, votes(&area, &reversed, false)[0]);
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
            Votes::from_headings(&[(0, 2), (180_000, 1)]).sweep().axis,
            BridgeDirection(150_000)
        );
        assert_eq!(
            Votes::from_headings(&[(90_000, 3), (20_000, 1)])
                .sweep()
                .axis,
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
            let mask = trace::construct(
                &area,
                &trace::Supports::from_um(&[guide]),
                &Default::default(),
                line,
                sweep,
            )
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
                samples(&area, &index::Index::from_um(&pair)).headings(),
                [(0, 5), (180_000, 4)].into()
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
        let shallow = || Votes::from_headings(&[(0, 4), (180_000, 5)]);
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
            axis(Votes::from_headings(&[(0, 4), (180_000, 4)]), interior),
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
    fn a_nearby_native_guide_must_not_snap_onto_the_edge_of_a_fixed_span() {
        // A 2713.86 µm lattice crosses the bank three times. The middle
        // strand is 0.14 µm beyond the body. Projecting it first skips a
        // whole pitch when looking for the first strictly exterior stop.
        let body = vec![vec![[3000, 0], [5286, 0], [5286, 2000], [3000, 2000]]];
        let bank = vec![vec![[0, -500], [10000, -500], [10000, 2500], [0, 2500]]];
        let [a, b, c] = [257_228, 528_614, 800_000];
        let raw = vec![vec![
            [a, -100_000],
            [a, 300_000],
            [b, 300_000],
            [b, -100_000],
            [c, -100_000],
            [c, 300_000],
        ]];
        let snapped = raw[0].iter().map(|p| p.map(|x| x / 100)).collect();
        let projected = guides::clip(&bank, &[snapped]).unwrap();
        let bank = geometry::FineRegions::from_regions(&bank);
        let line = Line {
            width_um: 400,
            pitch_um: 450,
        };
        let extent = |detail: Option<&GuideDetail>| {
            let supports = trace::Supports::for_bank(&bank, &projected, detail).unwrap();
            assert_eq!(supports.len(), 3);
            let result = trace::construct(
                &body,
                &supports,
                &Default::default(),
                line,
                Sweep::directed(180_000),
            )
            .unwrap()
            .grid();
            result
                .working_rings()
                .iter()
                .flatten()
                .map(|p| p[0])
                .max()
                .unwrap()
        };
        let detail = |on_lattice| GuideDetail::Grid {
            chains: Artifact::new(raw.clone()),
            on_lattice,
        };
        // PrintObject.cpp:3427 unions the traced sections with a
        // 0.1 µm safety offset after adding the anchor extension.
        let safety = 10;
        assert_eq!(extent(Some(&detail(true))), 568_614 + safety);
        assert_eq!(extent(Some(&detail(false))), 840_000 + safety);
        assert_eq!(extent(None), 840_000 + safety);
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
            &trace::Supports::from_um(&anchors),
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
            &trace::Supports::from_um(&wall),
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
            &trace::Supports::from_um(&anchors),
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
