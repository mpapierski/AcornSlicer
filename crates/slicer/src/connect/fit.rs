// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, LayerRegion::simplify_path and
//! libslic3r.h, SPARSE_INFILL_RESOLUTION (Bambu Lab and contributors).
use super::{ConnectInfill, ConnectedInfill, clears_walls};
use crate::{Point, Regions, Ring, WallPaths, bead::Line, classic, geometry, resolution};
use pipeline::{Artifact, LayerPort, Result, Stage};

const DEVIATION_UM: u32 = 40;

#[derive(Clone, Copy, Hash)]
struct Clearance {
    line: Line,
    allowance: i64,
}

impl ConnectInfill {
    pub(crate) fn fit(
        walks: &LayerPort<ConnectedInfill>,
        area: &LayerPort<Regions>,
        walls: &LayerPort<WallPaths>,
        first: Self,
        rest: Self,
    ) -> LayerPort<ConnectedInfill> {
        let limits = |stage: Self| Clearance {
            line: stage.grid.line,
            allowance: stage.overlap_um + i64::from(stage.deviation_um),
        };
        let limits = [limits(first), limits(rest)];
        let clearance = walks.context("Return clearance", move |_, id| {
            limits[usize::from(id.0 > 0)]
        });
        walks
            .zip(&area.zip(walls).zip(&clearance))
            .derive("Sparse fit inputs", |(paths, bounds)| {
                let (material, limits) = &**bounds;
                let active =
                    (paths.turns > 0).then(|| (material.0.clone(), material.1.clone(), **limits));
                (paths.clone(), active)
            })
            .map(Fit)
    }
}

#[derive(Hash)]
struct Fit;
impl Stage for Fit {
    type Input = (
        Artifact<ConnectedInfill>,
        Option<(Artifact<Regions>, Artifact<WallPaths>, Clearance)>,
    );
    type Output = ConnectedInfill;
    const NAME: &'static str = "Fit sparse paths";
    fn settings(&self) -> String {
        format!("Classic · {DEVIATION_UM} µm · wall clearance")
    }

    fn run(&self, (paths, bounds): &Self::Input) -> Result<Self::Output> {
        let mut chains = Vec::with_capacity(paths.chains.len());
        for path in &paths.chains {
            chains.push(match bounds {
                Some((area, walls, clearance))
                    if path.len() > 2 && paths.width_um > 2 * i64::from(DEVIATION_UM) =>
                {
                    project(path, area, walls, *clearance)?
                }
                _ => path.clone(),
            });
        }
        // Keep the accepted walk as a unit if two fitted chords could
        // meet across a narrow inlet, including on the same chain.
        if resolution::crosses_after_fit(&paths.chains, &chains) {
            chains.clone_from(&paths.chains);
        }
        Ok(ConnectedInfill {
            width_um: paths.width_um,
            turns: paths.turns,
            chains,
        })
    }
    fn bytes(out: &ConnectedInfill) -> usize {
        ConnectInfill::bytes(out)
    }
}

// Keep the original arc endpoints. Unlike a raw contour turn, a
// replacement must prove both clearance from the printed walls and
// coverage by the final sparse mask, with every hole and rim removed.
fn project(path: &[Point], area: &[Ring], walls: &WallPaths, clearance: Clearance) -> Result<Ring> {
    let tolerance = f64::from(DEVIATION_UM);
    let mut out = vec![path[0]];
    let mut add = |source: &[Point], candidate: Ring| -> Result<()> {
        let chosen = if source != candidate
            && classic::follows(source, &candidate, tolerance)
            && candidate
                .array_windows()
                .all(|edge| clears_walls(walls, *edge, clearance.line, clearance.allowance))
            && geometry::covers_path(area, &candidate)?
        {
            &candidate
        } else {
            source
        };
        out.extend_from_slice(&chosen[1..]);
        Ok(())
    };
    let mut start = 0;
    for arc in classic::wall_arcs(path, tolerance) {
        if arc.start > start {
            let line = &path[start..=arc.start];
            add(line, geometry::douglas_peucker(line, tolerance, false))?;
        }
        let span = &path[arc.start..=arc.end];
        add(
            span,
            arc.chords(path, tolerance).unwrap_or_else(|| span.to_vec()),
        )?;
        start = arc.end;
    }
    if start + 1 < path.len() {
        let line = &path[start..];
        add(line, geometry::douglas_peucker(line, tolerance, false))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Wall;

    fn turn() -> Ring {
        vec![[0, -2000], [0, 0], [1000, 60], [2000, 0], [2000, -2000]]
    }

    fn fit(chains: Vec<Ring>, holes: Regions, guards: Regions) -> ConnectedInfill {
        let mut area = vec![vec![[-500, -2100], [2500, -2100], [2500, 700], [-500, 700]]];
        area.extend(holes);
        let walls = WallPaths {
            loops: guards
                .into_iter()
                .map(|points| Wall {
                    points,
                    width_um: 400,
                    depth: 1,
                })
                .collect(),
        };
        let clearance = Clearance {
            line: Line {
                width_um: 400,
                pitch_um: 400,
            },
            allowance: 78,
        };
        Fit.run(&(
            Artifact::new(ConnectedInfill {
                width_um: 400,
                turns: 1,
                chains,
            }),
            Some((Artifact::new(area), Artifact::new(walls), clearance)),
        ))
        .unwrap()
    }

    #[test]
    fn fitting_changes_the_turn_and_preserves_both_strokes_and_free_ends() {
        let original = turn();
        let fitted = fit(vec![original.clone()], vec![], vec![]);
        assert_eq!(fitted.turns, 1);
        assert_eq!(fitted.width_um, 400);
        let path = &fitted.chains[0];
        assert_eq!(path[..2], original[..2]);
        assert_eq!(path[path.len() - 2..], original[3..]);
        assert!(path.len() > original.len());
        assert_eq!(fit(vec![original.clone()], vec![], vec![]), fitted);
        let reversed = original.into_iter().rev().collect();
        let back = fit(vec![reversed], vec![], vec![]);
        assert!(back.chains[0].iter().rev().eq(path.iter()));
    }

    #[test]
    fn sparse_turn_checks_chord_deviation_on_either_side_of_forty_microns() {
        // For each half of a 1.6 mm turn the maximum radial error is at
        // the chord midpoint. All three vertices lie on the circle. Raising
        // the middle point by 1 µm changes the error from 39.878 to 40.135 µm.
        for (height, accepted) in [(158, true), (159, false)] {
            let path = vec![[0, -2000], [0, 0], [800, height], [1600, 0], [1600, -2000]];
            let fitted = fit(vec![path.clone()], vec![], vec![]);
            assert_eq!(fitted.turns, 1);
            let [chain] = fitted.chains.as_slice() else {
                panic!("fitting split a connected walk");
            };
            assert_eq!(chain[..2], path[..2]);
            assert_eq!(chain[chain.len() - 2..], path[3..]);
            if accepted {
                assert!(chain.len() > path.len());
            } else {
                assert_eq!(chain, &path);
            }
        }
    }

    #[test]
    fn new_chords_must_clear_holes_walls_and_other_strands() {
        // At x = 500 the original is at y = 30 and the arc is at y ≈ 45.
        let original = vec![turn()];
        let hole = vec![[470, 38], [470, 52], [530, 52], [530, 38]];
        let wall = vec![[470, 360], [530, 360], [530, 600], [470, 600]];
        assert_eq!(fit(original.clone(), vec![hole], vec![]).chains, original);
        assert_eq!(fit(original.clone(), vec![], vec![wall]).chains, original);
        let separate = vec![turn(), vec![[500, 38], [500, 500]]];
        assert_eq!(fit(separate.clone(), vec![], vec![]).chains, separate);
    }

    #[test]
    fn first_and_last_segments_of_an_open_turn_are_not_adjacent() {
        let raw = vec![vec![[0, 0], [900, 0], [900, 500], [500, 10]]];
        let crossing = vec![vec![[0, 0], [900, 0], [900, 500], [500, -10]]];
        assert!(resolution::crosses_after_fit(&raw, &crossing));
        assert!(!resolution::crosses_after_fit(&raw, &raw));
    }
}
