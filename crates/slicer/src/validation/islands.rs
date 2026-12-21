//! Compare material islands with the actual local paths. The grouping is
//! independent of vertex rotation, order, travel and speed. Only the immediately
//! preceding layer can support a new deposit.
pub(crate) mod contact;
use super::{WarningKind, area::contains};
use crate::{Cuts, LayerId, LayerStack, Point, Regions, Ring, geometry::twice_area, planning::LayerPaths};
use contact::Stroke;
pub use mesh::MeshAudit;
use pipeline::{Artifact, Boundary, LayerPort, Port, Result, Stage, Window};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct SupportSettings {
    /// Conservative limit outside the convex hull of contacted strands.
    pub max_cantilever_um: u32,
    /// Maximum area and distance from a neighbouring bead for an omitted detail.
    pub max_detail_area_um2: u32,
    pub max_detail_gap_um: u32,
}

impl Default for SupportSettings {
    fn default() -> Self {
        Self {
            max_cantilever_um: 3000,
            max_detail_area_um2: 1_000_000,
            max_detail_gap_um: 50,
        }
    }
}

pub struct SupportBranch {
    pub mesh: Port<MeshAudit>,
    pub islands: LayerPort<IslandAudit>,
}

pub(super) type Results = (Artifact<MeshAudit>, Artifact<LayerStack<IslandAudit>>);

impl SupportBranch {
    pub(crate) fn build(
        settings: SupportSettings,
        cut: &Port<Cuts>,
        regions: &LayerPort<Regions>,
        paths: &LayerPort<LayerPaths>,
    ) -> Self {
        let adjacent = paths.window(-1..=1, Boundary::Empty).expect("adjacent layers");
        Self {
            mesh: cut.select("Shells", |c| &c.mesh),
            islands: regions.zip(&adjacent).map(CheckIslands {
                detail_area_um2: settings.max_detail_area_um2,
                detail_gap_um: settings.max_detail_gap_um,
            }),
        }
    }

    pub(crate) fn results(&self) -> Port<Results> {
        self.mesh.zip(&self.islands.all())
    }
}

/// Positions are in object-local micrometres. Counts of regions (solid
/// contours) and groups (connected beads) can legitimately differ.
#[derive(Debug, Default, PartialEq, Eq, Hash)]
pub struct IslandAudit {
    pub regions: usize,
    pub missing: Vec<Point>,
    /// Unprinted details near material above or below. Only tolerated for
    /// a single shell, so an entire independent part can never qualify.
    pub details: Vec<Point>,
    pub deposits: usize,
    pub groups: usize,
    /// Directed wall segments with no bead contact anywhere underneath.
    pub overhangs: Vec<crate::Segment>,
    pub detached: Vec<Point>,
    /// Longest uninterrupted length with no lower bead contact, including
    /// adjacent wall segments and the edge across a closed loop's seam.
    pub free_wall_um: u64,
    pub free_line_um: u64,
    pub max_reach_um: u64,
    pub farthest: Option<Point>,
}

impl SupportSettings {
    pub(super) fn warnings(
        self,
        (mesh, layers): &Results,
        mut emit: impl FnMut(WarningKind, Option<LayerId>, usize),
    ) {
        for (kind, count) in [
            (
                WarningKind::InvalidSurface,
                mesh.invalid_faces + usize::from(mesh.shells == 0),
            ),
            (WarningKind::UnbalancedShell, mesh.unbalanced_edges),
            (WarningKind::UnslicedShell, mesh.unsliced_shells),
        ] {
            if count > 0 {
                emit(kind, None, count);
            }
        }
        for (i, audit) in layers.iter().enumerate() {
            let details = if mesh.shells == 1 { 0 } else { audit.details.len() };
            for (kind, count) in [
                (WarningKind::MissingIsland, audit.missing.len() + details),
                (WarningKind::DetachedIsland, audit.detached.len()),
                (
                    WarningKind::Cantilever,
                    usize::from(audit.max_reach_um > u64::from(self.max_cantilever_um)),
                ),
            ] {
                if count > 0 {
                    emit(kind, Some(LayerId(i)), count);
                }
            }
        }
    }
}

pub(crate) fn collect(paths: &LayerPaths, out: &mut Vec<Stroke>) {
    collect_paths(paths, out, |_| {});
}

fn collect_paths(paths: &LayerPaths, out: &mut Vec<Stroke>, mut wall_end: impl FnMut(usize)) {
    let LayerPaths {
        walls,
        wall_cuts,
        gaps,
        sparse,
        top,
        bottom,
        solids,
        internal,
        external,
    } = paths;
    for (i, wall) in walls.loops.iter().enumerate() {
        let stroke = |s| Stroke::new(s, wall.width_um);
        if let Some(starts) = wall_cuts {
            out.extend(starts[i].pieces(wall).map(stroke));
        } else {
            out.extend(crate::geometry::edges(&wall.points).map(stroke));
        }
        wall_end(out.len());
    }
    for thin in [true, false] {
        for path in gaps.paths.iter().filter(|p| p.thin_wall == thin) {
            out.extend(path.segments().map(|(s, w)| Stroke::new(s, w)));
            if thin {
                wall_end(out.len());
            }
        }
    }
    out.extend(sparse.segments().map(|s| Stroke::new(s, sparse.width_um)));
    for path in &solids.paths {
        out.extend(
            path.points
                .array_windows()
                .map(|&s| Stroke::new(s, path.width_um)),
        );
    }
    for bridges in [internal, external] {
        out.extend(bridges.segments().map(|(s, width)| Stroke::new(s, width)));
    }
    for lines in [top, bottom] {
        for &[a, b] in &lines.segments {
            if a != b {
                out.push(Stroke::new([a, b], lines.width_um));
            }
        }
    }
}

// Assign a midpoint only to the innermost containing contour. A solid
// inside a hole cannot stand in for a missing surrounding annulus.
fn coverage<'a>(regions: &'a Regions, paths: &[Stroke], out: &mut IslandAudit) -> Vec<(i128, &'a Ring)> {
    let mut rings: Vec<_> = regions.iter().map(|r| (twice_area(r), r, false)).collect();
    rings.sort_by_key(|(area, _, _)| area.abs());
    out.regions = rings.iter().filter(|(area, _, _)| *area > 0).count();
    let mut pending = out.regions;
    for stroke in paths {
        if pending == 0 {
            break;
        }
        let [a, b] = stroke.ends;
        let mid = std::array::from_fn(|i| (a[i] + b[i]) as f64 / 2.);
        if let Some((area, _, seen)) = rings.iter_mut().find(|(_, ring, _)| contains(ring, mid))
            && *area > 0
            && !*seen
        {
            *seen = true;
            pending -= 1;
        }
    }
    rings
        .into_iter()
        .filter_map(|(area, ring, seen)| (area > 0 && !seen).then_some((area, ring)))
        .collect()
}

#[derive(Hash)]
struct CheckIslands {
    detail_area_um2: u32,
    detail_gap_um: u32,
}

impl Stage for CheckIslands {
    type Input = (Artifact<Regions>, Artifact<Window<LayerPaths>>);
    type Output = IslandAudit;
    const NAME: &'static str = "Check islands";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "Previous layer contact · detail ≤ {:.2} mm² within {:.3} mm of adjacent paths",
            self.detail_area_um2 as f64 / 1e6,
            self.detail_gap_um as f64 / 1000.
        )
    }
    fn run(&self, (regions, adjacent): &Self::Input) -> Result<IslandAudit> {
        let mut paths = Vec::new();
        let mut wall_ends = Vec::new();
        let current = adjacent.at(0).expect("current layer");
        collect_paths(current, &mut paths, |end| wall_ends.push(end));
        let mut out = IslandAudit {
            deposits: paths.len(),
            ..Default::default()
        };
        let missing = coverage(regions, &paths, &mut out);
        if let Some(previous) = adjacent.at(-1) {
            collect(previous, &mut paths);
        }
        contact::analyze(&paths, &wall_ends, adjacent.at(-1).is_none(), &mut out);
        // The next layer is evidence of a rounding loss at a feature
        // boundary only. It never counts as support for a deposited path.
        if !missing.is_empty() {
            let below = &paths[out.deposits..];
            let mut above = Vec::new();
            if let Some(next) = adjacent.at(1) {
                collect(next, &mut above);
            }
            for (area, ring) in missing {
                let near = |strokes: &[Stroke]| {
                    ring.iter()
                        .all(|&p| strokes.iter().any(|s| s.near(p, self.detail_gap_um)))
                };
                if out.deposits > 0
                    && !below.is_empty()
                    && !above.is_empty()
                    && area <= 2 * i128::from(self.detail_area_um2)
                    && (near(below) || near(&above))
                {
                    out.details.push(ring[0]);
                } else {
                    out.missing.push(ring[0]);
                }
            }
        }
        Ok(out)
    }
    fn bytes(out: &IslandAudit) -> usize {
        size_of::<IslandAudit>()
            + out.overhangs.capacity() * size_of::<crate::Segment>()
            + (out.missing.capacity() + out.details.capacity() + out.detached.capacity())
                * size_of::<Point>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_solid_inside_a_hole_cannot_replace_the_surrounding_ring() {
        let mut hole = vec![[100, 100], [9900, 100], [9900, 9900], [100, 9900]];
        hole.reverse();
        let regions = vec![
            vec![[0, 0], [10000, 0], [10000, 10000], [0, 10000]],
            hole,
            vec![[4000, 4000], [6000, 4000], [6000, 6000], [4000, 6000]],
        ];
        let mut out = IslandAudit::default();
        let paths = [Stroke::new([[4200, 5000], [5800, 5000]], 400)];
        let missing = coverage(&regions, &paths, &mut out);
        assert_eq!((out.regions, missing.len()), (2, 1));
        assert_eq!(missing[0].1, &regions[0]);
    }
}
