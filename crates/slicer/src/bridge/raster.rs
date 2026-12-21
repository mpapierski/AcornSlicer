// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear::fill_surface_by_lines,
//! Fill::_adjust_solid_spacing and Flow::with_spacing. See parent for attribution.
use super::{BridgeDirection, BridgeLines, BridgePath, BridgePaths, Surfaces, supported};
use crate::{
    Regions, Segment,
    bead::Line,
    connect::{BridgeGrid, bridge_turns},
    geometry,
};
use pipeline::{Artifact, Result, Stage};

#[derive(Hash)]
pub(super) struct SpanLines(pub Line);

#[derive(Hash)]
struct Pass {
    direction: BridgeDirection,
    reverse_sweep: bool,
    area: BridgeGrid,
    clips: Vec<Segment>,
    nominal: Line,
    line: Line,
    fitted_width_nm: i64,
}

#[derive(Hash, Default)]
pub struct BridgeDraft {
    passes: Vec<Pass>,
}

impl BridgeDraft {
    pub fn lines(&self) -> usize {
        self.passes.iter().map(|p| p.clips.len()).sum()
    }
    pub fn islands(&self) -> usize {
        self.passes.len()
    }

    /// One directed angle per island, before the route planner may
    /// reverse an entire connected chain.
    pub fn sweep_degrees(&self) -> impl Iterator<Item = f64> + '_ {
        self.passes
            .iter()
            .map(|p| f64::from(p.direction.0) / 1000. + if p.reverse_sweep { 180. } else { 0. })
    }

    pub(super) fn connect(
        &self,
        banks: &Regions,
        landing: impl Fn(crate::Point, i64) -> bool,
    ) -> Result<BridgePaths> {
        let mut lines = BridgeLines::default();
        let mut fits = Vec::new();
        let mut out = BridgePaths::default();
        for pass in &self.passes {
            let frame = pass.direction.frame().reversed(pass.reverse_sweep);
            let width_um = pass.line.width_um;
            let connected = bridge_turns(
                &pass.clips,
                &pass.area,
                pass.nominal,
                pass.line,
                &|point| landing(frame.restore(point), width_um),
                &mut out.split_turns,
            )?;
            if !out.directions.contains(&pass.direction) {
                out.directions.push(pass.direction);
            }
            for mut points in connected.chains {
                for p in &mut points {
                    *p = frame.restore(*p);
                }
                points.dedup();
                if points.len() < 2 {
                    continue;
                }
                if !supported(points[0], banks) || !supported(*points.last().unwrap(), banks) {
                    out.without_two_landings += 1;
                }
                fits.push(super::BridgeFit {
                    width_nm: pass.fitted_width_nm,
                    segments: points.len() - 1,
                });
                lines.paths.push(BridgePath { points, width_um });
            }
        }
        out.lines = Artifact::new(lines);
        out.fits = Artifact::new(fits);
        Ok(out)
    }
}

impl Stage for SpanLines {
    type Input = (Artifact<Surfaces>, Artifact<Regions>);
    type Output = BridgeDraft;
    const NAME: &'static str = "Bridge rows";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!("Per island · {} · up to 120% spacing", self.0)
    }
    fn run(&self, (surfaces, footprint): &Self::Input) -> Result<BridgeDraft> {
        let mut out = BridgeDraft::default();
        if footprint.is_empty() {
            return Ok(out);
        }
        self.0.validate()?;
        // Studio Fill.cpp 460–471 applies union_safety_offset_ex to
        // the first fill group when it contains multiple islands. Keep
        // its 0.1 µm margin through rotation, row fitting and the two
        // turn offsets. Dropping it can change which inner crossings
        // touch a row even when the rounded endpoints are identical.
        let key = |s: &super::BridgeSurface| (s.reverse_sweep, s.direction);
        let first = surfaces.iter().map(key).max();
        for surface in surfaces.iter() {
            let frame = surface.direction.frame().reversed(surface.reverse_sweep);
            let islands = geometry::components(&surface.area);
            let padded = Some(key(surface)) == first && islands.len() > 1;
            for island in islands {
                let area = if padded {
                    BridgeGrid::Working(
                        geometry::FinePolygons::new(&island)
                            .safety()?
                            .project(|p| frame.project(p))
                            .grid(),
                    )
                } else {
                    BridgeGrid::Object(frame.project_area(&island))
                };
                let (rings, line, step_nm, pattern) = match &area {
                    BridgeGrid::Object(area) => {
                        let ys = area[0].iter().map(|p| p[1]);
                        let span = ys.clone().max().unwrap() - ys.min().unwrap();
                        let (line, step_nm) = self.0.fit(span);
                        (
                            area.as_slice(),
                            line,
                            step_nm,
                            geometry::Pattern::Fitted { step_nm },
                        )
                    }
                    BridgeGrid::Working(area) => {
                        let rings = area.working_rings();
                        if rings.is_empty() {
                            continue;
                        }
                        let ys = rings.iter().flatten().map(|p| p[1]);
                        let span = ys.clone().max().unwrap() - ys.min().unwrap();
                        let (line, step_nm) = self.0.fit_working(span);
                        let step = step_nm / (1000 / geometry::FinePolygons::UNITS_PER_UM);
                        (rings, line, step_nm, geometry::Pattern::FittedGrid { step })
                    }
                };
                let clips = geometry::lines(rings, false, line, pattern)?;
                if clips.is_empty() {
                    continue;
                }
                out.passes.push(Pass {
                    direction: surface.direction,
                    reverse_sweep: surface.reverse_sweep,
                    area,
                    clips,
                    nominal: self.0,
                    line,
                    fitted_width_nm: step_nm + (self.0.width_um - self.0.pitch_um) * 1000,
                });
            }
        }
        Ok(out)
    }
    fn bytes(o: &BridgeDraft) -> usize {
        o.passes.capacity() * size_of::<Pass>()
            + o.passes
                .iter()
                .map(|p| {
                    let bytes = match &p.area {
                        BridgeGrid::Object(area) => crate::stages::Normalize::bytes(area),
                        BridgeGrid::Working(area) => area.bytes(),
                    };
                    bytes + p.clips.capacity() * size_of::<Segment>()
                })
                .sum::<usize>()
    }
}

#[derive(Hash)]
pub(super) struct Air;
impl Stage for Air {
    type Input = (
        Artifact<BridgeDraft>,
        Option<(
            Artifact<Regions>,
            Artifact<pipeline::Window<crate::WallPaths>>,
        )>,
    );
    type Output = BridgePaths;
    const NAME: &'static str = "Air bridge turns";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        "Full-density rectilinear · supported turns".into()
    }
    fn run(&self, (draft, support): &Self::Input) -> Result<BridgePaths> {
        let Some((banks, walls)) = support else {
            return Ok(BridgePaths::default());
        };
        draft.connect(banks, |p, width| {
            supported(p, banks)
                || [-1, 0].into_iter().any(|offset| {
                    walls
                        .at(offset)
                        .is_some_and(|paths| super::anchoring::meets_wall(paths, p, width))
                })
        })
    }
    fn bytes(out: &BridgePaths) -> usize {
        out.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BridgeSurface;

    #[test]
    fn fitting_keeps_the_gap_and_limits_the_spacing_in_a_narrow_pass() {
        let nominal = Line {
            width_um: 400,
            pitch_um: 450,
        };
        for (span, expected) in [(400, 450), (820, 540), (4670, 467)] {
            let (line, _) = nominal.fit(span);
            assert_eq!(line.pitch_um, expected);
            assert_eq!(line.pitch_um - line.width_um, 50);
        }
    }

    #[test]
    fn fitted_rows_use_the_integer_grid_before_rounding_the_positions() {
        // Seven intervals in 3157 µm. Studio truncates the spacing to 45,099
        // working units, then starts at (45,099 + 10) / 2 = 22,554 units.
        let area = Artifact::new(vec![vec![[0, 0], [8000, 0], [8000, 3157], [0, 3157]]]);
        let surfaces = Artifact::new(vec![BridgeSurface {
            area: area.clone(),
            reverse_sweep: false,
            direction: BridgeDirection(0),
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(surfaces, area)).unwrap();
        let pass = &draft.passes[0];
        let positions: Vec<_> = pass.clips.iter().map(|s| s[0][1]).collect();
        assert_eq!(positions, [226, 677, 1128, 1579, 2030, 2480, 2931]);
        assert_eq!(pass.line.width_um, 401);
        assert_eq!(pass.fitted_width_nm, 400_990);
        let joined = draft.connect(&Regions::new(), |_, _| true).unwrap();
        assert_eq!(joined.fits.len(), joined.lines.paths.len());
        // A 10 nm change can leave every µm-grid endpoint untouched.
        // Only the independent fit projection should change its key.
        let mut distinct = draft;
        distinct.passes[0].fitted_width_nm -= 10;
        let other = distinct.connect(&Regions::new(), |_, _| true).unwrap();
        assert_eq!(joined.lines.fingerprint(), other.lines.fingerprint());
        assert_ne!(joined.fits.fingerprint(), other.fits.fingerprint());
        assert!(joined.fits.iter().all(|f| f.width_nm == 400_990));
    }

    #[test]
    fn padded_islands_keep_the_extra_crossing_at_a_reentrant_corner() {
        let area = Artifact::new(vec![
            vec![
                [0, -2000],
                [5000, -2000],
                [5000, 280],
                [4700, 280],
                [4700, 422],
                [4600, 412],
                [4600, 650],
                [4500, 650],
                [4500, 2001],
                [0, 2001],
            ],
            vec![[9000, 0], [10000, 0], [10000, 1001], [9000, 1001]],
        ]);
        let surfaces = Artifact::new(vec![BridgeSurface {
            area: area.clone(),
            reverse_sweep: false,
            direction: BridgeDirection(0),
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 400,
        });
        let draft = stage.run(&(surfaces, area.clone())).unwrap();
        let pass = draft.passes.iter().find(|p| p.clips.len() == 10).unwrap();
        // Width 4001.2 µm, step 400.11 µm. Row six crosses the
        // short reverse slope of the inset as well as both side edges.
        assert!(matches!(pass.area, BridgeGrid::Working(_)));
        assert_eq!(pass.clips[5][0][1], 20055);
        let connected = draft.connect(&area, |_, _| true).unwrap();
        let lengths: Vec<_> = connected
            .lines
            .paths
            .iter()
            .filter(|p| p.points[0][0] < 6000)
            .map(|p| {
                p.points
                    .array_windows()
                    .filter(|[a, b]| a[0].abs_diff(b[0]) > 3000)
                    .count()
            })
            .collect();
        assert_eq!(lengths, [6, 4]);
    }

    #[test]
    fn rounded_offsets_do_not_discard_full_length_boundary_rows() {
        let area = Artifact::new(vec![vec![[0, 0], [10_000, 0], [10_000, 4053], [0, 4053]]]);
        let surfaces = Artifact::new(vec![BridgeSurface {
            area: area.clone(),
            reverse_sweep: false,
            direction: BridgeDirection(0),
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(surfaces, area.clone())).unwrap();
        assert_eq!(draft.lines(), 9);
        let loose = draft.connect(&area, |_, _| false).unwrap();
        assert_eq!(loose.lines.paths.len(), 9);
        for p in &loose.lines.paths {
            assert!(p.points[0][0].abs_diff(p.points[1][0]) > 9900);
        }
    }

    #[test]
    fn opposite_bearings_start_at_opposite_corners_before_path_ordering() {
        let area = Artifact::new(vec![vec![[0, 0], [10000, 0], [10000, 4053], [0, 4053]]]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let walk = |reverse_sweep| {
            let surface = BridgeSurface {
                area: area.clone(),
                direction: BridgeDirection(0),
                reverse_sweep,
            };
            let draft = stage
                .run(&(Artifact::new(vec![surface]), area.clone()))
                .unwrap();
            let paths = draft.connect(&area, |_, _| true).unwrap();
            assert_eq!(paths.lines.paths.len(), 1);
            assert_eq!(paths.directions, [BridgeDirection(0)]);
            assert_eq!(
                draft.sweep_degrees().next(),
                Some(if reverse_sweep { 180. } else { 0. })
            );
            paths.lines.paths[0].points.clone()
        };
        let (first, second) = (walk(false), walk(true));
        assert_ne!(first, second);
        assert_eq!(first.len(), second.len());
        for ([x, y], [u, v]) in first.into_iter().zip(second) {
            assert_eq!([x + u, y + v], [10000, 4053]);
        }
    }

    #[test]
    fn oblique_paths_stay_on_material_and_do_not_join_unsupported_turns() {
        let area = Artifact::new(vec![
            vec![[0, 0], [20000, 0], [20000, 15000], [0, 15000]],
            vec![[6000, 5000], [6000, 10000], [14000, 10000], [14000, 5000]],
        ]);
        let angle = BridgeDirection(31234);
        let surfaces = Artifact::new(vec![BridgeSurface {
            area: area.clone(),
            reverse_sweep: false,
            direction: angle,
        }]);
        let stage = SpanLines(Line {
            width_um: 400,
            pitch_um: 450,
        });
        let draft = stage.run(&(surfaces, area.clone())).unwrap();
        let loose = draft.connect(&area, |_, _| false).unwrap();
        let joined = draft.connect(&area, |_, _| true).unwrap();
        assert_eq!(joined.directions, [angle]);
        assert!(joined.lines.paths.len() < loose.lines.paths.len());
        assert!(loose.lines.paths.iter().all(|p| p.points.len() == 2));
        for (seg, _) in joined.lines.segments() {
            assert!(geometry::covers(&area, seg).unwrap(), "{seg:?}");
        }
        let repeat = draft.connect(&area, |_, _| true).unwrap();
        assert_eq!(joined.lines.fingerprint(), repeat.lines.fingerprint());
    }
}
