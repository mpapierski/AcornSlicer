// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillConcentricInternal, FillFloatingConcentric
//! and Arachne/WallToolPaths (Bambu Lab, Prusa Research, Ultimaker and
//! contributors). Geometry is object-local. The layer below only affects
//! how we classify, support and open these paths in subsequent stages.
mod junctions;
mod ordering;
mod skeleton;
mod spacing;

use super::{SolidPath, SolidPaths, concentric::Generate};
use crate::{Regions, bead, geometry, stages::Normalize};
use pipeline::{Artifact, Result, Stage};
use std::ops::Range;

#[derive(Default, Hash)]
pub struct BandPaths {
    pub raw: SolidPaths,
    pub variable_islands: usize,
    pub offset_islands: usize,
    pub filtered_islands: usize,
    pub(super) groups: Vec<Group>,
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
    floating: Vec<usize>,
}

#[derive(Hash)]
pub(super) struct Build(pub Generate);

impl Stage for Build {
    type Input = Option<(Artifact<Regions>, Artifact<Regions>)>;
    type Output = BandPaths;
    const NAME: &'static str = "Narrow strokes";
    const VERSION: u32 = 6;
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
        let mut out = BandPaths::default();
        let Some((narrow, interior)) = input else {
            return Ok(out);
        };
        self.0.line.validate()?;
        if self.0.nozzle_um == 0 {
            return Err("Expected positive nozzle diameter".into());
        }
        for part in geometry::components(narrow) {
            // A strip cannot run in the overlap allowance on top of a
            // printed wall. Keep its original parent for support tests.
            let cut = geometry::intersection(&part, interior)?;
            let mut islands = vec![];
            for material in geometry::components(&cut) {
                let start = out.raw.paths.len();
                let floating;
                if self.0.fitted
                    && let Some(paths) = self.variable(&material, start)?
                {
                    if paths.strokes.is_empty() {
                        out.filtered_islands += 1;
                        continue;
                    }
                    out.raw.paths.extend(paths.strokes);
                    floating = paths.floating;
                    out.variable_islands += 1;
                } else {
                    floating = vec![];
                    self.0.fill(&material, false, &mut out.raw)?;
                    out.offset_islands += 1;
                }
                islands.push(Island {
                    material,
                    range: start..out.raw.paths.len(),
                    floating,
                });
            }
            if !islands.is_empty() {
                out.groups.push(Group { part, islands });
            }
        }
        Ok(out)
    }
    fn bytes(out: &BandPaths) -> usize {
        out.raw.bytes()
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

impl Build {
    fn variable(&self, island: &Regions, start: usize) -> Result<Option<Variable>> {
        let line = self.0.line;
        let s = spacing::Strategy::new(line, self.0.nozzle_um);
        // WallToolPaths uses half of its 25 µm maximum deviation for a
        // small opening and closing before segment-site construction.
        let delta = 12_499;
        let contour = geometry::offset_chain_nm(island, &[-delta, 2 * delta, -delta])?;
        let mut contour = crate::resolution::simplify_contours(contour, line.pitch_um, 25)?;
        for ring in &mut contour {
            while ring.len() > 3 {
                let n = ring.len();
                let Some(i) = (0..n).find(|&i| {
                    let a = ring[(i + n - 1) % n];
                    let b = ring[i];
                    let c = ring[(i + 1) % n];
                    let length = |p: crate::Point, q: crate::Point| {
                        ((p[0] - q[0]) as f64).hypot((p[1] - q[1]) as f64)
                    };
                    (geometry::cross(a, b, c).abs() as f64)
                        <= length(a, b) * length(b, c) * 0.005_f64.sin()
                }) else {
                    break;
                };
                ring.remove(i);
            }
        }
        let contour = geometry::normalize(&contour)?;
        // removeSmallAreas compares the outer contour area with half
        // a pitch squared. Holes stay attached even below this threshold.
        let min_area4 = i128::from(line.pitch_um).pow(2);
        if contour
            .iter()
            .all(|r| geometry::twice_area(r) * 2 < min_area4)
        {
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
            floating,
        }))
    }
}

#[cfg(test)]
mod tests;
