// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear.cpp 3641–3873,
//! FillMonotonicLineWGapFill (Bambu Lab, Prusa Research and contributors).
//! Keep the exposed raster and its variable-width residuals separate until
//! routing. Neither changes the wall coverage that bounded the skin.
use crate::{
    Direction, GapPaths, InfillPaths, Regions,
    bead::Line,
    classic,
    geometry::{self, Insets, Pattern},
    stages::{Normalize, Rectilinear},
};
use pipeline::{Artifact, LayerPort, Result, Stage};

pub struct TopRaster {
    pub rows: LayerPort<TopRows>,
    pub material: LayerPort<Regions>,
    pub residual: LayerPort<Regions>,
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
}

impl Stage for Rows {
    type Input = (Artifact<Regions>, Artifact<(Direction, i64)>);
    type Output = TopRows;
    const NAME: &'static str = "Monotonic lines";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!("{} · object grid · inner crossings · no turns", self.line)
    }
    fn run(&self, (area, grid): &Self::Input) -> Result<TopRows> {
        self.line.validate()?;
        let (axis, center_nm) = **grid;
        let vertical = axis == Direction::Vertical;
        let along = usize::from(vertical);
        let across = 1 - along;
        let mut segments = vec![];
        let mut crossings = vec![];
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
                crossings.push([core[i][0], core[last][1]]);
                true
            });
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
            lines: Artifact::new(InfillPaths {
                runs,
                width_um: self.line.width_um,
                segments,
            }),
            island_ends: Artifact::new(ends),
            crossings: Artifact::new(crossings),
        })
    }
    fn bytes(out: &TopRows) -> usize {
        Rectilinear::bytes(&out.lines)
            + out.island_ends.capacity() * size_of::<usize>()
            + out.crossings.capacity() * size_of::<crate::Segment>()
    }
}

#[derive(Hash)]
struct Residual(Rows);
impl Stage for Residual {
    type Input = (Artifact<Regions>, Artifact<InfillPaths>);
    type Output = Regions;
    const NAME: &'static str = "Unfilled top";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "Subtract row spacing · {} · {:.2} µm pitch",
            self.0.line,
            self.0.step_nm as f64 / 1000.
        )
    }
    fn run(&self, (area, rows): &Self::Input) -> Result<Regions> {
        // FillMonotonicLineWGapFill subtracts polygons_covered_by_spacing.
        // Each row stops at its endpoint. Round caps here would consume
        // the adjacent pockets before the medial axis can reach them.
        use geometry::FinePolygons;
        let material = FinePolygons::new(area);
        // Stay on the working grid through both openings. Clipping the
        // narrow remainder to the original material happens before them.
        let pitch = self.0.step_nm as f64 / 1000.;
        let covered =
            FinePolygons::covered_by_runs(rows.segments.iter().map(|line| line.as_slice()), pitch)?;
        let free = material.difference(&covered)?.intersection(&material)?;
        let low = free.grow(-0.06 * pitch)?.grow(0.06 * pitch)?;
        let high = free.grow(-pitch)?.grow(pitch + 0.1)?;
        low.difference(&high)?.into_regions()
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

#[derive(Hash)]
struct Axes {
    line: Line,
    minimum_um: u32,
}
impl Stage for Axes {
    type Input = Regions;
    type Output = GapPaths;
    const NAME: &'static str = "Top gap paths";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!(
            "Medial axis · {} · minimum {} µm",
            self.line, self.minimum_um
        )
    }
    fn run(&self, area: &Regions) -> Result<GapPaths> {
        classic::surface_gaps(area, self.line, self.minimum_um)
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
        let residual = material
            .zip(&rows)
            .map_first(Residual(first), Residual(normal));
        let gaps = residual.map_first(
            Axes {
                line: first.line,
                minimum_um,
            },
            Axes {
                line: normal.line,
                minimum_um,
            },
        );
        (
            Self {
                rows: clips,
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
            .run(&(area, rows))
            .unwrap()
        };
        assert!(free(233).is_empty());
        assert_eq!(
            free(234),
            vec![vec![[0, 189], [4000, 189], [4000, 234], [0, 234]]]
        );
    }

    #[test]
    fn short_row_leaves_both_end_pockets_for_gap_fill() {
        let area = Artifact::new(vec![vec![[0, 0], [4000, 0], [4000, 400], [0, 400]]]);
        let rows = Artifact::new(InfillPaths {
            runs: vec![],
            segments: vec![[[1000, 200], [3000, 200]]],
            width_um: LINE.width_um,
        });
        let free = Residual(ROWS).run(&(area, rows)).unwrap();
        assert_eq!(
            free,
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
        let free = Residual(ROWS).run(&(material.clone(), rows)).unwrap();
        assert!(geometry::difference(&free, &material).unwrap().is_empty());
        let gaps = Axes {
            line: LINE,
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
