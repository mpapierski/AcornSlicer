// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, LayerRegion::simplify_path and
//! libslic3r.h, SPARSE_INFILL_RESOLUTION (Bambu Lab and contributors).
use super::{ConnectInfill, ConnectedInfill, NativeWalk, RowFrame, SparseWalk, clears_walls};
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
        walks: &LayerPort<SparseWalk>,
        area: &LayerPort<Regions>,
        walls: &LayerPort<WallPaths>,
        center: Point,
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
            .derive("Sparse fit inputs", move |(walk, bounds)| {
                let (material, limits) = &**bounds;
                let active = (walk.paths.turns > 0).then(|| FitBounds {
                    area: material.0.clone(),
                    walls: material.1.clone(),
                    clearance: **limits,
                    center: if walk.native.is_some() {
                        center
                    } else {
                        [0; 2]
                    },
                });
                (walk.clone(), active)
            })
            .map(Fit)
    }
}

#[derive(Hash)]
struct FitBounds {
    area: Artifact<Regions>,
    walls: Artifact<WallPaths>,
    clearance: Clearance,
    center: Point,
}

#[derive(Hash)]
struct Fit;
impl Stage for Fit {
    type Input = (Artifact<SparseWalk>, Option<FitBounds>);
    type Output = ConnectedInfill;
    const NAME: &'static str = "Fit sparse paths";
    fn settings(&self) -> String {
        format!("Classic · {DEVIATION_UM} µm · native turns when available · wall clearance")
    }

    const VERSION: u32 = 4;

    fn run(&self, (walk, bounds): &Self::Input) -> Result<Self::Output> {
        let Some(bounds) = bounds else {
            return Ok(ConnectedInfill {
                width_um: walk.paths.width_um,
                turns: 0,
                chains: walk.paths.chains.clone(),
            });
        };
        fit_walk(
            walk,
            &bounds.area,
            &bounds.walls,
            bounds.clearance,
            bounds.center,
        )
    }
    fn bytes(out: &ConnectedInfill) -> usize {
        ConnectInfill::bytes(out)
    }
}

// Choose turns before fitting, like FillRectilinear. Our additional
// clearance rule applies to deposited edges only. A rejected return
// restores both free ends without changing the order of the other links.
fn fit_walk(
    initial: &SparseWalk,
    area: &Regions,
    walls: &WallPaths,
    clearance: Clearance,
    center: Point,
) -> Result<ConnectedInfill> {
    let mut walk = initial;
    let mut retry;
    loop {
        let paths = &walk.paths;
        let mut chains = Vec::with_capacity(paths.chains.len());
        let mut retained = Vec::with_capacity(paths.chains.len());
        for (chain, path) in paths.chains.iter().enumerate() {
            let mut kept = vec![true; path.len() - 1];
            chains.push(
                if path.len() > 2 && paths.width_um > 2 * i64::from(DEVIATION_UM) {
                    let native = walk
                        .native
                        .as_ref()
                        .map(|n| (n.paths.chains[chain].as_slice(), n.frame));
                    project(path, native, center, &mut kept, area, walls, clearance)?
                } else {
                    path.clone()
                },
            );
            retained.push(kept);
        }
        // Compare like-for-like chains before splitting. A crossing
        // rejects the projection, not the subsequent wall check.
        if resolution::crosses_after_fit(&paths.chains, &chains) {
            chains.clone_from(&paths.chains);
            for kept in &mut retained {
                kept.fill(true);
            }
        }

        // Every replacement edge passed both guards in project(). Check
        // all retained contour edges, including any restored by rollback.
        // Free scanline ends intentionally extend closer to the wall.
        let mut rejected = Vec::new();
        for (index, link) in walk.returns.iter().enumerate() {
            let path = &paths.chains[link.chain];
            let kept = &retained[link.chain];
            let mut edge = link.first;
            while edge < link.last {
                if !kept[edge] {
                    edge += 1;
                    continue;
                }
                let first = edge;
                while edge < link.last && kept[edge] {
                    edge += 1;
                }
                if !printable(&path[first..=edge], area, walls, clearance)? {
                    rejected.push(index);
                    break;
                }
            }
        }
        if rejected.is_empty() {
            return Ok(ConnectedInfill {
                width_um: paths.width_um,
                turns: paths.turns,
                chains,
            });
        }
        // Fitting depends on both neighbours. Start again from the raw
        // fragments after each split. Every retry removes at least one link.
        retry = walk.split(&rejected)?;
        walk = &retry;
    }
}

impl SparseWalk {
    fn split(&self, rejected: &[usize]) -> Result<Self> {
        // A projected stroke can collapse to one point. Cutting just
        // one of two returns meeting there would move the endpoint of
        // the other return. Restore the entire touching group together.
        let mut veto = vec![false; self.returns.len()];
        for &i in rejected {
            veto[i] = true;
        }
        let mut start = 0;
        for group in self
            .returns
            .chunk_by(|a, b| a.chain == b.chain && a.last == b.first)
        {
            let flags = &mut veto[start..start + group.len()];
            if flags.contains(&true) {
                flags.fill(true);
            }
            start += group.len();
        }
        let count = veto.iter().filter(|&&b| b).count();
        // Veto groups are defined on projected vertices. Split on the
        // corresponding unrounded endpoints, then project anew so the
        // next fit sees the original free anchors on both sides.
        let (source, links) = match &self.native {
            Some(n) => (&n.paths, &n.returns),
            None => (&*self.paths, &self.returns),
        };
        let mut links = links.iter().enumerate().peekable();
        let mut chains = Vec::with_capacity(self.paths.chains.len() + count);
        let mut returns = Vec::with_capacity(self.returns.len() - count);
        for (chain, path) in source.chains.iter().enumerate() {
            let mut start = path[0];
            let mut offset = 0;
            while let Some((index, link)) = links.next_if(|(_, r)| r.chain == chain) {
                if veto[index] {
                    let mut fragment = vec![start];
                    if offset + 1 < link.first {
                        fragment.extend_from_slice(&path[offset + 1..link.first]);
                    }
                    fragment.push(link.anchors[0]);
                    chains.push(fragment);
                    start = link.anchors[1];
                    offset = link.last;
                } else {
                    returns.push(super::Return {
                        chain: chains.len(),
                        first: link.first - offset,
                        last: link.last - offset,
                        anchors: link.anchors,
                    });
                }
            }
            let mut fragment = vec![start];
            fragment.extend_from_slice(&path[offset + 1..]);
            chains.push(fragment);
        }
        if returns.len() + count != self.returns.len()
            || chains
                .iter()
                .any(|p| p.len() < 2 || p.array_windows().any(|[a, b]| a == b))
        {
            return Err("Invalid sparse return anchors".into());
        }
        let paths = ConnectedInfill {
            width_um: self.paths.width_um,
            turns: returns.len(),
            chains,
        };
        if let Some(native) = &self.native {
            return NativeWalk {
                paths,
                returns,
                frame: native.frame,
            }
            .into_walk()
            .ok_or_else(|| "Invalid projected sparse return anchors".into());
        }
        Ok(Self {
            on_lattice: self.on_lattice,
            native: None,
            paths: Artifact::new(paths),
            returns,
        })
    }
}

// Use the original sparse mask, including holes below the offset
// debris filter. Both intersections with a hole corner may round to
// one point in a clipped result. Test proper crossings exactly as well.
fn printable(
    path: &[Point],
    area: &[Ring],
    walls: &WallPaths,
    clearance: Clearance,
) -> Result<bool> {
    Ok(path.array_windows().all(|edge| {
        clears_walls(walls, *edge, clearance.line, clearance.allowance)
            && area
                .iter()
                .all(|r| geometry::edges(r).all(|rim| !geometry::crosses(*edge, rim)))
    }) && geometry::covers_path(area, path)?)
}

// Record which original edges survived so clearance can distinguish
// contour returns from free scanline anchors, even at coincident hits.
fn project(
    path: &[Point],
    native: Option<(&[Point], RowFrame)>,
    center: Point,
    retained: &mut [bool],
    area: &[Ring],
    walls: &WallPaths,
    clearance: Clearance,
) -> Result<Ring> {
    let tolerance = f64::from(DEVIATION_UM);
    let mut out = vec![path[0]];
    let mut first = 0;
    let mut add = |source: &[Point], candidate: Ring| -> Result<()> {
        let end = first + source.len() - 1;
        let chosen = if source != candidate
            && classic::follows(source, &candidate, tolerance)
            && printable(&candidate, area, walls, clearance)?
        {
            retained[first..end].fill(false);
            &candidate
        } else {
            source
        };
        first = end;
        out.extend_from_slice(&chosen[1..]);
        Ok(())
    };
    let mut start = 0;
    let (source, scale, arcs) = if let Some((raw, frame)) = native {
        let centered = raw
            .iter()
            .map(|p| [p[0] - center[0], p[1] - center[1]])
            .collect::<Ring>();
        let mut arcs = classic::fine_wall_arcs(&centered, tolerance);
        let mut offset = center;
        offset[frame.across] += frame.shift;
        for arc in &mut arcs {
            arc.translate_ticks(offset);
        }
        (raw, geometry::FinePolygons::UNITS_PER_UM as f64, arcs)
    } else {
        (path, 1., classic::wall_arcs(path, tolerance))
    };
    // Two hits a few ticks apart can share a projected vertex. Map
    // each span to the same edge indices used by the clearance checks.
    let indices = native
        .filter(|(raw, _)| raw.len() != path.len())
        .map(|(raw, frame)| frame.indexed(raw).map(|(i, _)| i).collect::<Vec<_>>());
    let index = |i: usize| indices.as_ref().map_or(i, |map| map[i]);
    let linear = |start: usize, end: usize| {
        let mut points = geometry::douglas_peucker(&source[start..=end], tolerance * scale, false);
        if let Some((_, frame)) = native {
            for p in &mut points {
                *p = frame.project(*p);
            }
            points.dedup();
        }
        points
    };
    for mut arc in arcs {
        if arc.start > start {
            add(
                &path[index(start)..=index(arc.start)],
                linear(start, arc.start),
            )?;
        }
        start = arc.end;
        arc.start = index(arc.start);
        arc.end = index(arc.end);
        if arc.start < arc.end {
            let span = &path[arc.start..=arc.end];
            add(
                span,
                arc.chords(path, tolerance).unwrap_or_else(|| span.to_vec()),
            )?;
        }
    }
    if start + 1 < source.len() {
        add(&path[index(start)..], linear(start, source.len() - 1))?;
    }
    debug_assert_eq!(first, retained.len());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{Boundary, Return, tests::stage};
    use super::*;
    use crate::{InfillPaths, Wall};

    fn walk_rows(area: &Regions, rows: &[i64]) -> SparseWalk {
        let config = stage(20);
        let clips = InfillPaths {
            runs: vec![],
            width_um: 400,
            segments: rows.iter().map(|&y| [[0, y], [6000, y]]).collect(),
        };
        let boundary = Boundary::Object(Artifact::new(area.clone()));
        let contours = config.inset().run(&boundary).unwrap();
        config
            .walk()
            .run(&(Artifact::new(clips), Some(Artifact::new(contours)), None))
            .unwrap()
    }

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
        let walk = SparseWalk {
            on_lattice: false,
            native: None,
            paths: Artifact::new(ConnectedInfill {
                width_um: 400,
                turns: 1,
                chains,
            }),
            returns: vec![Return {
                chain: 0,
                first: 1,
                last: 3,
                anchors: [[0, 100], [2000, 100]],
            }],
        };
        fit_walk(&walk, &area, &walls, clearance, [0; 2]).unwrap()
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
    fn complete_sparse_walk_needs_a_clear_fitted_turn() {
        // Two rows 2 mm apart. Their left return bends around a 60 µm ridge.
        // The raw link violates the wall guard. Test the Studio angular
        // boundary first, then move one vertex 1 µm off that boundary.
        let mut area = vec![vec![
            [-60, 0],
            [6000, 0],
            [6000, 4000],
            [-60, 4000],
            [60, 2000],
        ]];
        let mut selected = ConnectedInfill {
            width_um: 400,
            turns: 1,
            chains: vec![vec![
                [5980, 1000],
                [200, 1000],
                [260, 2000],
                [200, 3000],
                [5980, 3000],
            ]],
        };
        let split = ConnectedInfill {
            width_um: 400,
            turns: 0,
            chains: vec![
                vec![[5980, 1000], [20, 1000]],
                vec![[20, 3000], [5980, 3000]],
            ],
        };
        let limits = Clearance {
            line: Line {
                width_um: 400,
                pitch_um: 400,
            },
            allowance: 78,
        };
        let walls = |x| WallPaths {
            loops: vec![Wall {
                points: vec![[-800, 1450], [x, 1450], [x, 1510], [-800, 1510]],
                width_um: 400,
                depth: 1,
            }],
        };
        let clear = |walk: &ConnectedInfill, x| {
            walk.segments()
                .all(|edge| clears_walls(&walls(x), edge, limits.line, limits.allowance))
        };
        let walk = walk_rows(&area, &[1000, 3000]);
        assert_eq!(*walk.paths, selected);
        assert!(walk.anchors().eq([(0, [[20, 1000], [20, 3000]])]));
        // Exactly on +X, Studio declines the CCW arc. The original
        // turn cannot clear the wall even at x = -80.
        assert_eq!(
            fit_walk(&walk, &area, &walls(-80), limits, [0; 2]).unwrap(),
            split
        );

        area[0][4][1] += 1;
        selected.chains[0][2][1] += 1;
        let walk = walk_rows(&area, &[1000, 3000]);
        assert_eq!(*walk.paths, selected);
        let selected = &walk.paths;
        let run =
            |x, material: &Regions| fit_walk(&walk, material, &walls(x), limits, [0; 2]).unwrap();

        let fitted = run(-80, &area);
        assert!(!clear(selected, -80));
        assert!(clear(&fitted, -80));
        assert_eq!((fitted.turns, fitted.chains.len()), (1, 1));
        let chain = &fitted.chains[0];
        assert!(chain.len() > selected.chains[0].len());
        assert_eq!(chain[..2], selected.chains[0][..2]);
        assert_eq!(chain[chain.len() - 2..], selected.chains[0][3..]);

        // Minimum chord clearance falls from 320.35 to 319.36 µm.
        assert!(!clear(&fitted, -79));
        assert_eq!(run(-79, &area), split);

        // This 300 µm² hole lies between samples and below the 400 µm²
        // contour filter. Only the original mask retains it.
        let mut cut = area.clone();
        cut.push(vec![[236, 1435], [236, 1460], [248, 1460], [248, 1435]]);
        assert!(geometry::covers_path(&cut, &selected.chains[0]).unwrap());
        assert!(!geometry::covers_path(&cut, chain).unwrap());
        assert_eq!(run(-80, &cut), split);

        // The fitted edge from [226,1249] to [245,1499] cuts the upper
        // left corner by less than a micron in X. Rounded clipping alone
        // can erase both intersections even on this larger hole.
        let mut corner = area.clone();
        corner.push(vec![[242, 1435], [242, 1462], [260, 1462], [260, 1435]]);
        let crosses = |path: &[Point]| {
            path.array_windows()
                .any(|&edge| geometry::edges(&corner[1]).any(|rim| geometry::crosses(edge, rim)))
        };
        assert!(!crosses(&selected.chains[0]));
        assert!(crosses(chain));
        assert_eq!(run(-80, &corner), split);

        // Only the projection crosses this strand. Rolling it back must
        // not restore the unsafe raw return as a printable segment.
        let strand = vec![[236, 1450], [1000, 1450]];
        let mut chains = selected.chains.clone();
        chains.push(strand.clone());
        let crossing = SparseWalk {
            on_lattice: false,
            native: None,
            paths: Artifact::new(ConnectedInfill {
                width_um: 400,
                turns: 1,
                chains,
            }),
            returns: walk.returns.clone(),
        };
        let printed = fit_walk(&crossing, &area, &walls(-80), limits, [0; 2]).unwrap();
        assert_eq!(printed.turns, 0);
        assert_eq!(printed.chains[..2], split.chains);
        assert_eq!(printed.chains[2], strand);
    }

    #[test]
    fn split_walk_rebases_remaining_returns_on_their_raw_fragment() {
        let area = vec![vec![[0, 0], [6000, 0], [6000, 8000], [0, 8000]]];
        let walk = walk_rows(&area, &[1000, 3000, 5000, 7000]);
        assert_eq!(walk.paths.turns, 3);
        let split = walk.split(&[0, 2]).unwrap();
        assert_eq!(split.paths.turns, 1);
        assert_eq!(
            split.paths.chains[1],
            [[20, 3000], [5800, 3000], [5800, 5000], [20, 5000]]
        );
        let middle = split.returns[0];
        assert_eq!((middle.chain, middle.first, middle.last), (1, 1, 2));
        let all = split.split(&[0]).unwrap();
        assert_eq!(*all.paths, *walk.split(&[0, 1, 2]).unwrap().paths);
        assert_eq!(all.paths.chains.len(), 4);
        assert_eq!(all.paths.turns, 0);
    }

    #[test]
    fn rounded_hits_share_a_vertex_without_moving_an_adjacent_turn() {
        let walk = SparseWalk {
            on_lattice: false,
            native: None,
            paths: Artifact::new(ConnectedInfill {
                width_um: 400,
                turns: 2,
                chains: vec![vec![
                    [6000, 1000],
                    [200, 1000],
                    [500, 3000],
                    [800, 5000],
                    [6000, 5000],
                ]],
            }),
            returns: vec![
                Return {
                    chain: 0,
                    first: 1,
                    last: 2,
                    anchors: [[20, 1000], [320, 3000]],
                },
                Return {
                    chain: 0,
                    first: 2,
                    last: 3,
                    anchors: [[680, 3000], [620, 5000]],
                },
            ],
        };
        for cut in [0, 1] {
            let split = walk.split(&[cut]).unwrap();
            assert_eq!(split.paths.turns, 0);
            assert_eq!(
                split.paths.chains,
                [
                    vec![[6000, 1000], [20, 1000]],
                    vec![[320, 3000], [680, 3000]],
                    vec![[620, 5000], [6000, 5000]],
                ]
            );
        }
    }

    #[test]
    fn first_and_last_segments_of_an_open_turn_are_not_adjacent() {
        let raw = vec![vec![[0, 0], [900, 0], [900, 500], [500, 10]]];
        let crossing = vec![vec![[0, 0], [900, 0], [900, 500], [500, -10]]];
        assert!(resolution::crosses_after_fit(&raw, &crossing));
        assert!(!resolution::crosses_after_fit(&raw, &raw));
    }

    #[test]
    fn native_return_fit_precedes_projection_and_checks_deposited_chords() {
        // Tagged ArcFitter::do_arc_fitting, 4000 ticks. A single tick
        // changes the accepted arc [1,3] to a polyline. Both raw turns
        // have exactly the same projection at 1 µm.
        let make = |height| {
            Artifact::new(
                NativeWalk {
                    frame: RowFrame {
                        across: 0,
                        shift: -25,
                    },
                    paths: ConnectedInfill {
                        width_um: 400,
                        turns: 1,
                        chains: vec![vec![
                            [25, -200_000],
                            [25, 0],
                            [80_025, height],
                            [160_025, 0],
                            [160_025, -200_000],
                        ]],
                    },
                    returns: vec![Return {
                        chain: 0,
                        first: 1,
                        last: 3,
                        anchors: [[25, 18_049], [160_025, 18_051]],
                    }],
                }
                .into_walk()
                .unwrap(),
            )
        };
        let arc = make(15_845);
        let line = make(15_846);
        assert_eq!(arc.paths.fingerprint(), line.paths.fingerprint());
        assert_ne!(arc.fingerprint(), line.fingerprint());
        let at = |walk: &SparseWalk, hole, y, center| {
            let mut area = vec![vec![[-500, -2100], [2500, -2100], [2500, 700], [-500, 700]]];
            if hole {
                area.push(vec![[386, 104], [386, 132], [414, 132], [414, 104]]);
            }
            let walls = WallPaths {
                loops: vec![Wall {
                    points: vec![[390, y], [410, y], [410, 650], [390, 650]],
                    width_um: 400,
                    depth: 1,
                }],
            };
            let limits = Clearance {
                line: Line {
                    width_um: 400,
                    pitch_um: 400,
                },
                allowance: 78,
            };
            fit_walk(walk, &area, &walls, limits, center).unwrap()
        };
        // Same raw coordinates on a different source mesh. In this frame
        // both perpendicular feet have negative Y. Studio truncates
        // toward zero and accepts [1,3] even at 15_846 ticks.
        assert!(at(&line, false, 600, [100_025, 100_000]).chains[0].len() > 5);
        let run = |walk: &SparseWalk, hole, y| at(walk, hole, y, [25, 0]);
        assert!(run(&arc, false, 600).chains[0].len() > 5);
        assert_eq!(run(&line, false, 600), *line.paths);
        assert_eq!(run(&arc, true, 600), *arc.paths);
        assert_eq!(run(&arc, false, 420), *arc.paths);
        let split = run(&arc, false, 345);
        assert_eq!(split.turns, 0);
        assert_eq!(
            split.chains,
            [vec![[0, -2000], [0, 180]], vec![[1600, 181], [1600, -2000]],]
        );
    }

    #[test]
    fn touching_projected_turns_restore_native_anchors_before_refitting() {
        let walk = NativeWalk {
            frame: RowFrame {
                across: 0,
                shift: 0,
            },
            paths: ConnectedInfill {
                width_um: 400,
                turns: 3,
                chains: vec![vec![
                    [0, -200_000],
                    [0, 0],
                    [160_000, 0],
                    [160_000, -1],
                    [320_000, -1],
                    [320_000, 200_000],
                    [400_000, 215_846],
                    [480_000, 200_000],
                    [480_000, -200_000],
                ]],
            },
            returns: vec![
                Return {
                    chain: 0,
                    first: 1,
                    last: 2,
                    anchors: [[0, 18_001], [160_000, 18_003]],
                },
                Return {
                    chain: 0,
                    first: 3,
                    last: 4,
                    anchors: [[160_000, -18_049], [320_000, -18_051]],
                },
                Return {
                    chain: 0,
                    first: 5,
                    last: 7,
                    anchors: [[320_000, 218_000], [480_000, 218_000]],
                },
            ],
        }
        .into_walk()
        .unwrap();
        assert_eq!(walk.paths.chains[0].len(), 8);
        let split = walk.split(&[0]).unwrap();
        assert_eq!(split.paths.turns, 1);
        assert_eq!(split.paths.chains[1], [[1600, 180], [1600, -180]]);
        assert_eq!(split.paths.chains[2][0], [3200, -181]);
        let raw = &split.native.as_ref().unwrap().paths.chains[2];
        assert_eq!(raw[0], [320_000, -18_051]);
        assert_eq!(raw[2], [400_000, 215_846]);
        let area = vec![vec![
            [-500, -2100],
            [5500, -2100],
            [5500, 2500],
            [-500, 2500],
        ]];
        let walls = WallPaths {
            loops: vec![Wall {
                points: vec![[500, 200], [600, 200], [600, 400], [500, 400]],
                width_um: 400,
                depth: 1,
            }],
        };
        let limits = Clearance {
            line: Line {
                width_um: 400,
                pitch_um: 400,
            },
            allowance: 78,
        };
        let fitted = fit_walk(&walk, &area, &walls, limits, [320_000, 200_000]).unwrap();
        assert_eq!(fitted, *split.paths);
    }
}
