// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear.cpp 3641–3873,
//! FillMonotonicLineWGapFill (Bambu Lab, Prusa Research and contributors).
//! Keep the exposed raster and its variable-width residuals separate until
//! routing. Neither changes the wall coverage that bounded the skin.
mod links;
mod sweep;
use crate::{
    Direction, GapPaths, InfillPaths, Regions,
    bead::Line,
    classic,
    geometry::{self, Insets, Pattern},
    stages::{Normalize, Rectilinear},
};
use links::Neighbors;
use pipeline::{Artifact, LayerPort, Result, Stage};
pub(crate) use sweep::short_link;
pub use sweep::{TopRowVisit, TopSweep};

pub struct TopRaster {
    pub rows: LayerPort<TopRows>,
    pub sweep: LayerPort<TopSweep>,
    pub material: LayerPort<Regions>,
    pub residual: LayerPort<TopResidual>,
    pub gaps: LayerPort<GapPaths>,
}

#[derive(Hash)]
struct Material;
type Masks = (Artifact<Regions>, Artifact<Regions>);
impl Stage for Material {
    type Input = Masks;
    type Output = Regions;
    const NAME: &'static str = "Top without overlap";
    fn settings(&self) -> String {
        "Exposed top inside the wall-free area".into()
    }
    fn run(&self, (area, unexpanded): &Masks) -> Result<Regions> {
        geometry::intersection(area, unexpanded)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

#[derive(Hash, Clone, Copy)]
pub(crate) struct Rows {
    pub line: Line,
    pub step_nm: i64,
}

/// Distinct islands have independent monotonic scans. Keep these ranges
/// alongside the clips so order changes never run polygon clipping.
#[derive(Hash)]
pub struct TopRows {
    pub lines: Artifact<InfillPaths>,
    pub island_ends: Artifact<Vec<usize>>,
    /// First and last inner crossings in the direction of each exposed row.
    pub crossings: Artifact<Vec<crate::Segment>>,
    /// Number of additional row pieces scheduled at pinches of the inner contour.
    pub pinch_splits: usize,
    /// Precedence by inner contour, scoped independently to each pass.
    neighbors: Artifact<Vec<Neighbors>>,
}

impl TopRows {
    /// Number of adjacency constraints supplied by the actual contour.
    pub fn contour_links(&self) -> usize {
        self.neighbors
            .iter()
            .map(|n| match n {
                Neighbors::Contours(links) => links.len(),
                Neighbors::Intervals => 0,
            })
            .sum()
    }

    /// Passes where the clipped strokes and contour crossings disagreed.
    pub fn interval_passes(&self) -> usize {
        self.neighbors
            .iter()
            .filter(|n| matches!(n, Neighbors::Intervals))
            .count()
    }
}

impl Stage for Rows {
    type Input = (Artifact<Regions>, Artifact<(Direction, i64)>);
    type Output = TopRows;
    const NAME: &'static str = "Monotonic lines";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!(
            "{} · object grid · inner contour links · no turns",
            self.line
        )
    }
    fn run(&self, (area, grid): &Self::Input) -> Result<TopRows> {
        self.line.validate()?;
        let (axis, center_nm) = **grid;
        let vertical = axis == Direction::Vertical;
        let along = usize::from(vertical);
        let across = 1 - along;
        let mut segments = vec![];
        let mut crossings = vec![];
        let mut neighbors = vec![];
        let mut pinch_splits = 0;
        let mut ends = vec![];
        let mut runs = vec![];
        for island in geometry::components(area) {
            let outer =
                Insets::with_miter_limit(&island, 3.).at_um(self.step_nm as f64 * 0.00005)?;
            let inner =
                Insets::with_miter_limit(&outer, 3.).at_um(self.step_nm as f64 * 0.00045)?;
            if inner.is_empty() {
                continue;
            }
            let mut rows = geometry::lines(
                &outer,
                vertical,
                self.line,
                Pattern::Sparse {
                    center_nm: center_nm + self.step_nm / 2,
                    step_nm: self.step_nm,
                    full: false,
                },
            )?;
            // Only a row with an inner crossing can carry a full bead.
            // Compare intervals on the same scanline so a disconnected
            // sliver never borrows a crossing from a different interval.
            let mut core = geometry::clip_segments(&inner, rows.iter().copied(), true)?;
            core.sort_unstable_by_key(|s| (s[0][across], s[0][along]));
            let mut i = 0;
            let first = crossings.len();
            let mut pairs = Vec::with_capacity(rows.len());
            rows.retain(|[p, q]| {
                while i < core.len()
                    && (core[i][1][across], core[i][1][along]) <= (p[across], p[along])
                {
                    i += 1;
                }
                if i == core.len()
                    || core[i][0][across] != p[across]
                    || core[i][0][along] >= q[along]
                {
                    return false;
                }
                let mut last = i;
                while last + 1 < core.len()
                    && core[last + 1][0][across] == p[across]
                    && core[last + 1][0][along] < q[along]
                {
                    last += 1;
                }
                pairs.push(i..last + 1);
                true
            });
            if !rows.is_empty() {
                if pairs.iter().any(|span| span.len() > 1) {
                    // Studio skips the first grid column even if clipping removes it.
                    let sign: i64 = if vertical { -1 } else { 1 };
                    let min = island
                        .iter()
                        .flatten()
                        .map(|p| sign * p[across])
                        .min()
                        .unwrap();
                    let origin = center_nm * sign;
                    let first_nm = origin
                        + (min * 1000 - origin).div_euclid(self.step_nm) * self.step_nm
                        + self.step_nm / 2;
                    let first_scan = (sign * first_nm + 500).div_euclid(1000);
                    let before = rows.len();
                    links::split_pinches(
                        &inner, &core, &mut rows, &mut pairs, vertical, first_scan,
                    );
                    pinch_splits += rows.len() - before;
                }
                crossings.extend(
                    pairs
                        .iter()
                        .map(|span| [core[span.start][0], core[span.end - 1][1]]),
                );
                let events = pairs.iter().map(|span| 2 * span.len()).collect();
                neighbors.push(links::neighbors(
                    &inner,
                    &rows,
                    events,
                    vertical,
                    self.step_nm,
                ));
            }
            if vertical {
                crossings[first..].reverse();
                rows.reverse();
            }
            if !rows.is_empty() {
                // Retain the pass of each independent line through placement.
                // A zero-flow link between rows is never a deposited edge.
                let pass = ends.len();
                for row in rows {
                    segments.push(row);
                    runs.push(crate::SkinRun {
                        pass,
                        end: segments.len(),
                        width_um: self.line.width_um,
                    });
                }
                ends.push(segments.len());
            }
        }
        Ok(TopRows {
            pinch_splits,
            lines: Artifact::new(InfillPaths {
                runs,
                width_um: self.line.width_um,
                segments,
            }),
            island_ends: Artifact::new(ends),
            crossings: Artifact::new(crossings),
            neighbors: Artifact::new(neighbors),
        })
    }
    fn bytes(out: &TopRows) -> usize {
        Rectilinear::bytes(&out.lines)
            + out.island_ends.capacity() * size_of::<usize>()
            + out.crossings.capacity() * size_of::<crate::Segment>()
            + out.neighbors.capacity() * size_of::<Neighbors>()
            + out.neighbors.iter().map(Neighbors::bytes).sum::<usize>()
    }
}

/// Unfilled top surface. The viewport draws the projected rings, but
/// tracing and cache keys must distinguish sub-micrometre clearances.
#[derive(Hash)]
pub struct TopResidual {
    pub regions: Regions,
    detail: geometry::FineRegions,
}

impl TopResidual {
    fn new(detail: geometry::FineRegions) -> Result<Self> {
        let regions = detail.polygons().into_regions()?;
        Ok(Self { regions, detail })
    }
}

type TopSpacing = (Artifact<InfillPaths>, Artifact<Vec<crate::Segment>>);

#[derive(Hash)]
struct Residual(Rows);
impl Stage for Residual {
    type Input = (Artifact<Regions>, Artifact<TopSpacing>);
    type Output = TopResidual;
    const NAME: &'static str = "Unfilled top";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!(
            "Subtract row and link spacing · {} · {:.2} µm pitch",
            self.0.line,
            self.0.step_nm as f64 / 1000.
        )
    }
    fn run(&self, (area, spacing): &Self::Input) -> Result<TopResidual> {
        let (rows, links) = &**spacing;
        // FillMonotonicLineWGapFill subtracts polygons_covered_by_spacing.
        // Each row stops at its endpoint. Round caps here would consume
        // the adjacent pockets before the medial axis can reach them.
        use geometry::FinePolygons;
        let material = FinePolygons::new(area);
        // Stay on the working grid through both openings. Clipping the
        // narrow remainder to the original material happens before them.
        let pitch = self.0.step_nm as f64 / 1000.;
        // ExtrusionMultiPath measures each child independently, including
        // its zero-flow links. They must not acquire joined corners.
        let strokes = rows
            .segments
            .iter()
            .chain(links.iter())
            .map(|line| line.as_slice());
        let covered = FinePolygons::covered_by_runs(strokes, pitch)?;
        let free = material.difference(&covered)?.intersection(&material)?;
        let low = free.grow(-0.06 * pitch)?.grow(0.06 * pitch)?;
        let high = free.grow(-pitch)?.grow(pitch + 0.1)?;
        TopResidual::new(low.difference(&high)?.grid())
    }
    fn bytes(out: &TopResidual) -> usize {
        Normalize::bytes(&out.regions) + out.detail.bytes()
    }
}

#[derive(Hash)]
struct Axes {
    rows: Rows,
    minimum_um: u32,
}
impl Stage for Axes {
    type Input = TopResidual;
    type Output = GapPaths;
    const NAME: &'static str = "Top gap paths";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!(
            "Medial axis · 10 nm sites · {} · {:.2} µm pitch · minimum {} µm",
            self.rows.line,
            self.rows.step_nm as f64 / 1000.,
            self.minimum_um
        )
    }
    fn run(&self, area: &TopResidual) -> Result<GapPaths> {
        classic::surface_gaps(
            &area.detail,
            self.rows.line,
            self.rows.step_nm,
            self.minimum_um,
        )
    }
    fn bytes(out: &GapPaths) -> usize {
        out.bytes()
    }
}

impl TopRaster {
    pub(crate) fn build(
        area: &LayerPort<Regions>,
        unexpanded: &LayerPort<Regions>,
        grid: &LayerPort<(Direction, i64)>,
        first: Rows,
        normal: Rows,
        minimum_um: u32,
    ) -> (Self, LayerPort<InfillPaths>) {
        let material = area.zip(unexpanded).map(Material);
        let clips = material.zip(grid).map_first(first, normal);
        let rows = clips.select("Exposed lines", |clip| &clip.lines);
        let sweep = clips.map(sweep::Sweep);
        let links = sweep.select("Zero-flow spacing links", |s| &s.links);
        let residual = material
            .zip(&rows.zip(&links))
            .map_first(Residual(first), Residual(normal));
        let gaps = residual.map_first(
            Axes {
                rows: first,
                minimum_um,
            },
            Axes {
                rows: normal,
                minimum_um,
            },
        );
        (
            Self {
                rows: clips,
                sweep,
                material,
                residual,
                gaps,
            },
            rows,
        )
    }

    pub(crate) fn with_perimeter_gaps(&self, walls: &LayerPort<GapPaths>) -> LayerPort<GapPaths> {
        walls
            .zip(&self.gaps)
            .derive("Variable paths", |(walls, tops)| {
                let mut paths = (**walls).clone();
                paths.top_count = tops.paths.len();
                paths.paths.extend(tops.paths.iter().cloned());
                paths
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LINE: Line = Line {
        width_um: 443,
        pitch_um: 400,
    };
    const ROWS: Rows = Rows {
        line: LINE,
        step_nm: 400_000,
    };

    #[test]
    fn only_a_pinched_inner_contour_splits_the_middle_of_a_top_pass() {
        // With the 400 µm pitch above, the first inset is 20 µm and the
        // second is 180 µm. A neck below 400 µm closes only the inner ring.
        for direction in [Direction::Horizontal, Direction::Vertical] {
            let along = usize::from(direction == Direction::Vertical);
            let center = |lo: i64, hi: i64, x1: i64, x2: i64| {
                let mut neck = if lo == -700 {
                    vec![
                        [-4000, -700],
                        [4000, -700],
                        [4000, 700],
                        [x2, 700],
                        [x2, hi],
                        [x1, hi],
                        [x1, 700],
                        [-4000, 700],
                    ]
                } else {
                    vec![
                        [-4000, -700],
                        [x1, -700],
                        [x1, lo],
                        [x2, lo],
                        [x2, -700],
                        [4000, -700],
                        [4000, 700],
                        [x2, 700],
                        [x2, hi],
                        [x1, hi],
                        [x1, 700],
                        [-4000, 700],
                    ]
                };
                if along == 1 {
                    for p in &mut neck {
                        *p = [-p[1], p[0]];
                    }
                }
                let rows = ROWS
                    .run(&(
                        Artifact::new(vec![neck]),
                        Artifact::new((direction, -200_000)),
                    ))
                    .unwrap();
                let pass = sweep::Sweep.run(&rows).unwrap();
                assert_eq!(rows.interval_passes(), 0);
                assert_eq!(rows.crossings.len(), rows.lines.segments.len());
                assert_eq!(&**rows.island_ends, &[pass.order.len()]);
                let mut center: Vec<_> = rows
                    .lines
                    .segments
                    .iter()
                    .filter(|s| s[0][1 - along] == 0)
                    .map(|s| [s[0][along], s[1][along]])
                    .collect();
                center.sort_unstable();
                assert_eq!(rows.pinch_splits, center.len() - 1);
                assert_eq!(center.iter().map(|[a, b]| b - a).sum::<i64>(), 7960);
                center
            };
            // One notch makes two inner intervals on one continuous contour.
            assert_eq!(center(-700, 100, -1000, 1000), [[-3980, 3980]]);
            assert_eq!(center(-201, 201, -1000, 1000), [[-3980, 3980]]);
            assert_eq!(center(-199, 199, -1000, 1000), [[-3980, 0], [0, 3980]]);
            assert_eq!(center(-100, 100, -1100, 900), [[-3980, -100], [-100, 3980]]);
        }
    }
    #[test]
    fn each_row_keeps_its_island_pass_without_adding_connection_edges() {
        let square = |x| vec![[x, 0], [x + 4000, 0], [x + 4000, 2000], [x, 2000]];
        let islands = Artifact::new(vec![square(0), square(5000)]);
        let rows = ROWS
            .run(&(islands, Artifact::new((Direction::Horizontal, 0))))
            .unwrap();
        assert_eq!(rows.island_ends.len(), 2);
        let lines = &rows.lines;
        assert_eq!(lines.runs.len(), lines.segments.len());
        for (i, run) in lines.runs.iter().enumerate() {
            assert_eq!(run.pass, usize::from(i >= rows.island_ends[0]));
            assert_eq!(
                lines.run(i),
                (std::slice::from_ref(&lines.segments[i]), LINE.width_um)
            );
        }
    }

    #[test]
    fn inner_endpoints_follow_the_exposed_rows_on_both_axes() {
        let material = Artifact::new(vec![
            vec![[0, 0], [6400, 0], [6400, 5000], [0, 5000]],
            vec![[1200, 1200], [1200, 3200], [3200, 3200], [3200, 1200]],
        ]);
        for (along, direction) in [Direction::Horizontal, Direction::Vertical]
            .into_iter()
            .enumerate()
        {
            let rows = ROWS
                .run(&(material.clone(), Artifact::new((direction, 0))))
                .unwrap();
            assert!(!rows.crossings.is_empty());
            assert_eq!(rows.crossings.len(), rows.lines.segments.len());
            for ([p, q], [a, b]) in rows.lines.segments.iter().zip(rows.crossings.iter()) {
                assert_eq!(p[1 - along], a[1 - along]);
                assert_eq!(q[1 - along], b[1 - along]);
                assert!(p[along] < a[along] && a[along] < b[along] && b[along] < q[along]);
            }
        }
    }

    fn unlinked(rows: Artifact<InfillPaths>) -> Artifact<TopSpacing> {
        Artifact::new((rows, Artifact::new(vec![])))
    }

    #[test]
    fn spacing_clearance_is_decided_before_rounding_the_stroke() {
        // The narrow opening keeps 12% of pitch. A 376.9 µm row with
        // Studio's 0.1 µm guard leaves 45.45 µm in the 234 µm strip;
        // snapping that opening first loses it. A 233 µm strip is too thin.
        let free = |height| {
            let area = Artifact::new(vec![vec![[0, 0], [4000, 0], [4000, height], [0, height]]]);
            let rows = Artifact::new(InfillPaths {
                runs: vec![],
                segments: vec![[[0, 0], [4000, 0]]],
                width_um: 420,
            });
            Residual(Rows {
                line: Line {
                    width_um: 420,
                    pitch_um: 377,
                },
                step_nm: 376900,
            })
            .run(&(area, unlinked(rows)))
            .unwrap()
        };
        assert!(free(233).regions.is_empty());
        assert_eq!(
            free(234).regions,
            vec![vec![[0, 189], [4000, 189], [4000, 234], [0, 234]]]
        );
    }

    #[test]
    fn equal_previews_can_straddle_the_top_axis_width_threshold() {
        // At a pitch of 376.90 µm, the minimum width is 45.228 µm.
        // Expanding a 45 µm pocket to 45.20 or 45.40 leaves exactly
        // the same preview. Only the wider pocket can carry a strand.
        let pocket = geometry::FinePolygons::new(&[vec![[0, 0], [4000, 0], [4000, 45], [0, 45]]]);
        let residual = |offset| {
            let sites = pocket.grow(offset).unwrap().grid();
            Artifact::new(TopResidual::new(sites).unwrap())
        };
        let narrow = residual(0.10);
        let wide = residual(0.20);
        assert_eq!(narrow.regions, wide.regions);
        assert_ne!(narrow.fingerprint(), wide.fingerprint());
        let axes = Axes {
            rows: Rows {
                line: Line {
                    width_um: 420,
                    pitch_um: 377,
                },
                step_nm: 376_900,
            },
            minimum_um: 0,
        };
        assert!(axes.run(&narrow).unwrap().paths.is_empty());
        let paths = axes.run(&wide).unwrap();
        assert_eq!(paths.paths.len(), 1);
        assert!(paths.paths[0].widths_um.iter().all(|&w| w == 88));
    }

    #[test]
    fn a_temporary_link_excludes_a_pocket_without_changing_the_raster() {
        let area = Artifact::new(vec![vec![[0, 0], [4000, 0], [4000, 400], [0, 400]]]);
        let rows = Artifact::new(InfillPaths {
            runs: vec![],
            segments: vec![[[0, 200], [1500, 200]], [[2500, 200], [4000, 200]]],
            width_um: LINE.width_um,
        });
        let free = Residual(ROWS)
            .run(&(area.clone(), unlinked(rows.clone())))
            .unwrap();
        assert_eq!(
            free.regions,
            vec![vec![[1500, 0], [2500, 0], [2500, 400], [1500, 400]]]
        );
        let links = Artifact::new(vec![[[1500, 200], [2500, 200]]]);
        let spacing = Artifact::new((rows.clone(), links));
        let covered = Residual(ROWS).run(&(area, spacing)).unwrap();
        assert!(covered.detail.is_empty());
        assert_eq!(rows.segments.len(), 2);
    }

    #[test]
    fn short_row_leaves_both_end_pockets_for_gap_fill() {
        let area = Artifact::new(vec![vec![[0, 0], [4000, 0], [4000, 400], [0, 400]]]);
        let rows = Artifact::new(InfillPaths {
            runs: vec![],
            segments: vec![[[1000, 200], [3000, 200]]],
            width_um: LINE.width_um,
        });
        let free = Residual(ROWS).run(&(area, unlinked(rows))).unwrap();
        assert_eq!(
            free.regions,
            vec![
                vec![[0, 0], [1000, 0], [1000, 400], [0, 400]],
                vec![[3000, 0], [4000, 0], [4000, 400], [3000, 400]]
            ]
        );
    }

    #[test]
    fn hole_and_narrow_return_do_not_borrow_a_crossing_from_another_interval() {
        // The narrow finger on the right crosses the same scanlines as
        // the wider left half, but cannot carry a full-width bead.
        let material = Artifact::new(vec![
            vec![
                [0, 0],
                [6400, 0],
                [6400, 5000],
                [6200, 5000],
                [6200, 800],
                [0, 800],
            ],
            vec![[0, 800], [4800, 800], [4800, 5000], [0, 5000]],
            vec![[1200, 1200], [1200, 3200], [3200, 3200], [3200, 1200]],
        ]);
        let material = Artifact::new(geometry::normalize(&material).unwrap());
        let rows = ROWS
            .run(&(material.clone(), Artifact::new((Direction::Horizontal, 0))))
            .unwrap()
            .lines;
        assert!(!rows.segments.is_empty());
        for &[p, q] in &rows.segments {
            assert_eq!(p[1], q[1]);
            if (1200..3200).contains(&p[1]) {
                assert!(q[0] <= 1200 || p[0] >= 3200);
            }
            if p[1] > 800 {
                assert!(q[0] <= 4800);
            }
        }
        let free = Residual(ROWS)
            .run(&(material.clone(), unlinked(rows)))
            .unwrap();
        assert!(
            geometry::difference(&free.regions, &material)
                .unwrap()
                .is_empty()
        );
        let gaps = Axes {
            rows: ROWS,
            minimum_um: 0,
        }
        .run(&free)
        .unwrap();
        assert!(
            gaps.paths
                .iter()
                .any(|path| path.points.iter().any(|p| p[0] > 6200 && p[1] > 2000))
        );
    }
}
