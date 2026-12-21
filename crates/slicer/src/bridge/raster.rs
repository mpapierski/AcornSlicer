// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear::fill_surface_by_lines,
//! Fill::_adjust_solid_spacing and Flow::with_spacing. See parent for attribution.
use super::{BridgeDirection, BridgeLines, BridgePath, BridgePaths, Surfaces, supported};
use crate::{InfillPaths, Regions, bead::Line, connect::bridge_turns, geometry};
use pipeline::{Artifact, Result, Stage};

#[derive(Hash)]
pub(super) struct SpanLines(pub Line);

fn fit(span: i64, nominal: Line) -> (Line, i64) {
    // Carry fractional micrometres through the grid. A bridge maintains
    // the same air gap between beads when a wider pitch is required.
    let nominal_nm = nominal.pitch_um * 1000;
    let width = span * 1000;
    let intervals = (width - 1) / nominal_nm;
    let step_nm = if intervals > 0 {
        ((width - 1) / intervals).min(nominal_nm * 6 / 5)
    } else {
        nominal_nm
    };
    let pitch_um = (step_nm + 500) / 1000;
    (
        Line {
            width_um: nominal.width_um + pitch_um - nominal.pitch_um,
            pitch_um,
        },
        step_nm,
    )
}

#[derive(Hash)]
struct Pass {
    direction: BridgeDirection,
    area: Regions,
    clips: InfillPaths,
    nominal: Line,
    line: Line,
}

#[derive(Hash, Default)]
pub struct BridgeDraft {
    passes: Vec<Pass>,
}

impl BridgeDraft {
    pub fn lines(&self) -> usize {
        self.passes.iter().map(|p| p.clips.segments.len()).sum()
    }
    pub fn islands(&self) -> usize {
        self.passes.len()
    }

    pub(super) fn connect(
        &self,
        banks: &Regions,
        landing: impl Fn(crate::Point, i64) -> bool,
    ) -> Result<BridgePaths> {
        let mut lines = BridgeLines::default();
        let mut out = BridgePaths::default();
        for pass in &self.passes {
            let frame = pass.direction.frame();
            let width_um = pass.line.width_um;
            let connected =
                bridge_turns(&pass.clips, &pass.area, pass.nominal, pass.line, &|point| {
                    landing(frame.restore(point), width_um)
                })?;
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
                lines.paths.push(BridgePath { points, width_um });
            }
        }
        out.lines = Artifact::new(lines);
        Ok(out)
    }
}

impl Stage for SpanLines {
    type Input = (Artifact<Surfaces>, Artifact<Regions>);
    type Output = BridgeDraft;
    const NAME: &'static str = "Bridge rows";
    fn settings(&self) -> String {
        format!("Per island · {} · up to 120% spacing", self.0)
    }
    fn run(&self, (surfaces, footprint): &Self::Input) -> Result<BridgeDraft> {
        let mut out = BridgeDraft::default();
        if footprint.is_empty() {
            return Ok(out);
        }
        self.0.validate()?;
        for surface in surfaces.iter() {
            let frame = surface.direction.frame();
            for island in geometry::components(&surface.area) {
                let area = frame.project_area(&island);
                let ys = area[0].iter().map(|p| p[1]);
                let span = ys.clone().max().unwrap() - ys.min().unwrap();
                let (line, step_nm) = fit(span, self.0);
                let segments =
                    geometry::lines(&area, false, line, geometry::Pattern::Fitted { step_nm })?;
                if segments.is_empty() {
                    continue;
                }
                let clips = InfillPaths {
                    runs: Vec::new(),
                    width_um: line.width_um,
                    segments,
                };
                out.passes.push(Pass {
                    direction: surface.direction,
                    area,
                    clips,
                    nominal: self.0,
                    line,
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
                    crate::stages::Normalize::bytes(&p.area)
                        + crate::stages::Rectilinear::bytes(&p.clips)
                })
                .sum::<usize>()
    }
}

#[derive(Hash)]
pub(super) struct Air;
impl Stage for Air {
    type Input = (Artifact<BridgeDraft>, Artifact<Regions>);
    type Output = BridgePaths;
    const NAME: &'static str = "Air bridge turns";
    fn settings(&self) -> String {
        "Full-density rectilinear · supported turns".into()
    }
    fn run(&self, (draft, banks): &Self::Input) -> Result<BridgePaths> {
        draft.connect(banks, |p, _| supported(p, banks))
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
            let (line, _) = fit(span, nominal);
            assert_eq!(line.pitch_um, expected);
            assert_eq!(line.pitch_um - line.width_um, 50);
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
