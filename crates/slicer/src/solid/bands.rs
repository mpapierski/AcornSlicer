// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillConcentricInternal, FillFloatingConcentric
//! and Arachne/WallToolPaths (Bambu Lab, Prusa Research, Ultimaker and
//! contributors). Geometry is object-local. The layer below only affects
//! how we classify, support and open these paths in subsequent stages.
mod junctions;
mod openings;
pub(super) use openings::{Candidates, Openings};
mod ordering;
mod skeleton;
mod spacing;

use super::{SolidPath, SolidPaths, concentric::Generate};
use crate::{Regions, bead, geometry, stages::Normalize};
use pipeline::{Artifact, Result, Stage};
use std::ops::Range;

#[derive(Default, Hash)]
pub struct BandPaths {
    pub raw: Artifact<SolidPaths>,
    pub variable_islands: usize,
    pub offset_islands: usize,
    pub filtered_islands: usize,
    pub(super) groups: Artifact<Vec<Group>>,
    pub(super) openings: Artifact<Openings>,
}

impl BandPaths {
    pub fn fitted_loops(&self) -> usize {
        self.openings.len()
    }
}

#[derive(Hash)]
pub(super) struct Group {
    pub part: Regions,
    pub islands: Vec<Island>,
}

#[derive(Hash)]
pub(super) struct Island {
    pub material: Regions,
    pub range: Range<usize>,
    /// Order of the same raw strokes for a floating island.
    floating: Vec<usize>,
}

impl Island {
    pub(super) fn traversal(&self, vertical: bool) -> impl Iterator<Item = usize> + '_ {
        self.range.clone().map(move |i| {
            if vertical && !self.floating.is_empty() {
                self.floating[i - self.range.start]
            } else {
                i
            }
        })
    }
}

#[derive(Default)]
struct Variable {
    strokes: Vec<SolidPath>,
    openings: Vec<(usize, Candidates)>,
    floating: Vec<usize>,
}

type Detail = (
    Artifact<geometry::FineRegions>,
    Artifact<super::grouping::SourceContours>,
);

#[derive(Hash)]
pub(super) struct Material {
    narrow: Artifact<Regions>,
    interior: Artifact<Regions>,
    detail: Option<Artifact<Detail>>,
}

impl Material {
    pub(super) fn select(
        (narrow, interior): &(Artifact<Regions>, Artifact<Regions>),
        detail: Option<Artifact<Detail>>,
    ) -> Option<Self> {
        (!narrow.is_empty()).then(|| Self {
            narrow: narrow.clone(),
            interior: interior.clone(),
            detail,
        })
    }

    // Fill.cpp:864: intersect the no-overlap limit with the parent
    // enlarged by the 10-tick clipping margin. Keep the native cut for
    // WallToolPaths cleanup, but only when each printed island has one
    // unambiguous counterpart, including the holes.
    fn cuts(
        &self,
        parent: &Regions,
        printed: &[Regions],
    ) -> Result<Vec<Option<geometry::FineRegions>>> {
        let fallback = || vec![None; printed.len()];
        let Some(detail) = &self.detail else {
            return Ok(fallback());
        };
        if printed.is_empty() {
            return Ok(vec![]);
        }
        let (limit, contours) = &**detail;
        let mask = match contours.get(parent) {
            Some(original) => original.scan()?,
            None => geometry::FineRegions::from_regions(parent).scan()?,
        };
        let cut = limit.polygons().intersection(&mask.group_margin()?)?.grid();
        let mut matched = fallback();
        for child in cut.components() {
            let projected = child.polygons().into_regions()?;
            if projected.len() != child.working_rings().len() {
                return Ok(fallback());
            }
            let mut owner = None;
            for (i, island) in printed.iter().enumerate() {
                if !geometry::intersection(island, &projected)?.is_empty() {
                    if owner.is_some()
                        || matched[i].is_some()
                        || !crate::resolution::preserves_contours(island, &projected)
                    {
                        return Ok(fallback());
                    }
                    owner = Some(i);
                }
            }
            let Some(i) = owner else {
                return Ok(fallback());
            };
            matched[i] = Some(child);
        }
        if matched.iter().any(Option::is_none) {
            return Ok(fallback());
        }
        Ok(matched)
    }
}

#[derive(Hash)]
pub(super) struct Build(pub Generate);

impl Stage for Build {
    type Input = Option<Material>;
    type Output = BandPaths;
    const NAME: &'static str = "Narrow strokes";
    const VERSION: u32 = 19;
    fn settings(&self) -> String {
        let mode = if self.0.fitted {
            "Variable width"
        } else {
            "Concentric offsets"
        };
        format!(
            "{mode} · {} · {:.2} mm nozzle",
            self.0.line,
            self.0.nozzle_um as f64 / 1000.
        )
    }
    fn run(&self, input: &Self::Input) -> Result<BandPaths> {
        let Some(input) = input else {
            return Ok(BandPaths::default());
        };
        let mut out = BandPaths::default();
        let mut raw = SolidPaths::default();
        let mut groups = Vec::new();
        let mut openings = Openings::default();
        self.0.line.validate()?;
        if self.0.nozzle_um == 0 {
            return Err("Expected positive nozzle diameter".into());
        }
        for part in geometry::components(&input.narrow) {
            // A strip cannot run in the overlap allowance on top of a
            // printed wall. Keep its original parent for support tests.
            let cut = geometry::intersection(&part, &input.interior)?;
            let printed = geometry::components(&cut);
            let detail = input.cuts(&part, &printed)?;
            let mut islands = vec![];
            for (material, native) in printed.into_iter().zip(detail) {
                let start = raw.paths.len();
                let floating;
                if self.0.fitted
                    && let Some(paths) = self.variable(&material, start, native.as_ref())?
                {
                    if paths.strokes.is_empty() {
                        out.filtered_islands += 1;
                        continue;
                    }
                    for (i, candidates) in paths.openings {
                        openings.insert(&paths.strokes[i].points, candidates);
                    }
                    raw.paths.extend(paths.strokes);
                    floating = paths.floating;
                    out.variable_islands += 1;
                } else {
                    floating = vec![];
                    self.0.fill(&material, false, &mut raw)?;
                    out.offset_islands += 1;
                }
                islands.push(Island {
                    material,
                    range: start..raw.paths.len(),
                    floating,
                });
            }
            if !islands.is_empty() {
                groups.push(Group { part, islands });
            }
        }
        out.raw = Artifact::new(raw);
        out.groups = Artifact::new(groups);
        out.openings = Artifact::new(openings);
        Ok(out)
    }
    fn bytes(out: &BandPaths) -> usize {
        out.raw.bytes()
            + out.openings.bytes()
            + out.groups.capacity() * size_of::<Group>()
            + out
                .groups
                .iter()
                .map(|g| {
                    Normalize::bytes(&g.part)
                        + g.islands.capacity() * size_of::<Island>()
                        + g.islands
                            .iter()
                            .map(|i| {
                                Normalize::bytes(&i.material)
                                    + i.floating.capacity() * size_of::<usize>()
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
}

// Studio WallToolPaths.cpp:311–360, 476. The site opening can detach
// small positive contours from a printable island. Compare each outer
// area with (pitch / 2)² before snapping. A hole follows its own parent,
// regardless of its area.
fn printable_outline(prepared: geometry::FinePolygons, pitch_um: i64) -> Result<Regions> {
    let pitch = i128::from(pitch_um) * i128::from(geometry::FinePolygons::UNITS_PER_UM);
    let sites = prepared.grid();
    let retained = sites
        .components()
        .filter(|part| geometry::twice_area(&part.working_rings()[0]) * 2 >= pitch * pitch)
        .collect();
    geometry::FineRegions::combine(retained)
        .polygons()
        .into_regions()
}

impl Build {
    fn variable(
        &self,
        island: &Regions,
        start: usize,
        native: Option<&geometry::FineRegions>,
    ) -> Result<Option<Variable>> {
        if let Some(native) = native
            && let Some(paths) = self.trace(island, start, native.polygons())?
        {
            // The margin is for clipping only. Both masks must contain
            // the complete strokes after taper subdivision.
            for path in &paths.strokes {
                let lifted: Vec<_> = path
                    .points
                    .iter()
                    .map(|p| p.map(|x| x * geometry::FinePolygons::UNITS_PER_UM))
                    .collect();
                if !geometry::covers_path(island, &path.points)?
                    || !geometry::covers_path(native.working_rings(), &lifted)?
                {
                    return self.trace(island, start, geometry::FinePolygons::new(island));
                }
            }
            return Ok(Some(paths));
        }
        self.trace(island, start, geometry::FinePolygons::new(island))
    }

    fn trace(
        &self,
        island: &Regions,
        start: usize,
        source: geometry::FinePolygons,
    ) -> Result<Option<Variable>> {
        let line = self.0.line;
        let s = spacing::Strategy::new(line, self.0.nozzle_um);
        let contour = printable_outline(source.narrow_outline()?, line.pitch_um)?;
        if contour.is_empty() {
            return Ok(Some(Variable::default()));
        }
        let components = geometry::components(&contour);
        if components.len() != 1 || contour.len() != island.len() {
            return Ok(None);
        }
        let contour = &components[0];
        // Union may have introduced a coincident site or straight run at a
        // touching vertex. Segment diagrams require unambiguous sites.
        let mut seen = std::collections::BTreeSet::new();
        for ring in contour {
            for (i, &p) in ring.iter().enumerate() {
                let n = ring.len();
                if !seen.insert(p)
                    || geometry::cross(ring[(i + n - 1) % n], p, ring[(i + 1) % n]) == 0
                {
                    return Ok(None);
                }
            }
        }
        let Ok(mut graph) = skeleton::Skeleton::build(contour, s) else {
            return Ok(None);
        };
        if graph.nodes.iter().all(|n| 2. * n.radius < s.min_feature) {
            return Ok(Some(Variable::default()));
        }
        graph.distribute(s);
        let Some(groups) = junctions::paths(&graph, island, line.pitch_um)? else {
            return Ok(None);
        };
        let mut result = vec![];
        let mut openings = vec![];
        let mut depth = None;
        let mut pass = start;
        let mut ids = Vec::with_capacity(groups.len());
        for group in &groups {
            let inset = group.depth;
            let samples = &group.samples;
            if depth != Some(inset) {
                depth = Some(inset);
                pass = start + result.len();
            }
            if samples.iter().any(|s| s.spacing <= 0.) {
                return Ok(None);
            }
            let Some((points, widths_um)) = bead::variable(samples, line.width_um - line.pitch_um)
            else {
                ids.push(None);
                continue;
            };
            if let Some(candidates) = group.candidates(&points) {
                openings.push((result.len(), candidates));
            }
            ids.push(Some(start + result.len()));
            result.push(SolidPath {
                monotonic: false,
                from_loop: points.first() == points.last(),
                floating: vec![false; points.len() - 1],
                component: Some(start),
                pass,
                vertical: false,
                width_um: widths_um[0],
                points,
                widths_um,
            });
        }
        let floating = if result.len() > 1 {
            ordering::floating(&groups)
                .into_iter()
                .filter_map(|i| ids[i])
                .collect()
        } else {
            vec![]
        };
        Ok((!result.is_empty()).then_some(Variable {
            strokes: result,
            openings,
            floating,
        }))
    }
}

#[cfg(test)]
mod tests;
