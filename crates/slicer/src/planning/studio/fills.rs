// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, GCode::Island::Region::append,
//! GCode::extrude_infill and VariableWidth.cpp (Bambu Lab, Prusa Research
//! and contributors). Flatten sortable strokes, preserve no_sort batches.
use super::{Candidate, Ends, Island, IslandOrder, LocalOrder, LocalPath, Thin, chain};
use crate::{
    Fill, SolidPath, WallStart,
    planning::{LayerPaths, monotonic},
};

pub(super) enum Entity {
    Stroke(Candidate),
    Locked(Ends, LocalOrder),
}

impl Entity {
    pub(super) fn ends(&self) -> Ends {
        match self {
            Self::Stroke(c) => Ends::stroke(*c),
            Self::Locked(ends, _) => *ends,
        }
    }

    pub(super) fn append(&self, reverse: bool, order: &mut LocalOrder) {
        match self {
            Self::Stroke(c) => {
                let mut c = *c;
                if reverse {
                    c.reverse();
                }
                order.push(c.path);
            }
            Self::Locked(_, paths) => {
                debug_assert!(!reverse);
                order.extend_from_slice(paths);
            }
        }
    }
}

// A vertical speed role can also be a transverse replacement over
// sparse fill. Only uniform open strokes of one pass are independently
// sortable. Connected chains and variable-width collections stay intact.
fn sortable(component: &[SolidPath]) -> bool {
    component
        .iter()
        .all(|p| p.pass == component[0].pass && p.reversible() && p.widths_um.is_empty())
}

// MedialAxis::build prepends the backward arm. Our compact graph
// stores the opposite direction. VariableWidth.cpp appends each open
// path in seed order before GCode::extrude_infill chains it. Coincident
// entry points make both emission order and initial direction observable.
fn open_gap_runs(index: usize, widths: &[i64]) -> impl Iterator<Item = LocalPath> + '_ {
    let mut from = widths.len();
    widths.chunk_by(|a, b| a == b).rev().map(move |run| {
        let to = from - run.len();
        let path = LocalPath::GapRun { index, from, to };
        from = to;
        path
    })
}

fn same_surface(
    a: &SolidPath,
    b: &SolidPath,
    surfaces: &[std::ops::Range<usize>],
    slices: &IslandOrder,
) -> bool {
    if a.component == b.component {
        return a.component.is_some() || a.pass == b.pass;
    }
    let (Some(left), Some(right)) = (a.component, b.component) else {
        return false;
    };
    // These are ordered, disjoint ranges of draft IDs, not path offsets.
    let index = surfaces.partition_point(|surface| surface.end <= left);
    surfaces.get(index).is_some_and(|s| {
        s.contains(&left) && s.contains(&right) && {
            // A shared fill source never allows chaining across slice islands.
            let island = slices.owner(a.points[0]);
            island < slices.contours.len() && island == slices.owner(b.points[0])
        }
    })
}

// FillConcentricInternal.cpp: append one clipped polygon, then chain the
// openings of *all* thick polylines accumulated for the current surface.
// FillFloatingConcentric.cpp appends siblings in their supported order.
// Both produce one no_sort collection. Never reverse its constituent strokes.
fn solid_collection(component: &[SolidPath], first: usize) -> LocalOrder {
    let mut ids = Vec::with_capacity(component.len());
    for pass in component.chunk_by(|a, b| a.pass == b.pass && a.component == b.component) {
        ids.extend(ids.len()..ids.len() + pass.len());
        if !pass[0].vertical && !pass[0].widths_um.is_empty() && ids.len() > 1 {
            let openings: Vec<_> = ids
                .iter()
                .map(|&i| Ends::point(component[i].points[0]))
                .collect();
            ids = chain::order(&openings, None)
                .into_iter()
                .map(|(i, _)| ids[i])
                .collect();
        }
    }
    ids.into_iter()
        .map(|i| LocalPath::Line {
            fill: Fill::Solid,
            index: first + i,
            reverse: false,
        })
        .collect()
}

pub(super) fn assign(
    input: &LayerPaths,
    starts: &[WallStart],
    top_ends: &[usize],
    crossings: &[crate::Segment],
    surfaces: &[std::ops::Range<usize>],
    slices: &IslandOrder,
    islands: &mut [Island],
) {
    let candidate = |p| Candidate::new(p, input, starts);
    let line = |fill, index| LocalPath::Line {
        fill,
        index,
        reverse: false,
    };
    let gaps = &input.gaps;
    let ordinary = &gaps.paths[..gaps.paths.len() - gaps.top_count];
    for (i, p) in ordinary.iter().enumerate().filter(|(_, p)| p.thin_wall) {
        let c = candidate(line(p.fill(), i));
        islands[slices.owner(c.start)].thin.push(Thin {
            path: c,
            from_loop: p.from_loop,
        });
    }
    let mut add = |entity: Entity| {
        islands[slices.owner(entity.ends().start)]
            .fills
            .push(entity)
    };
    let locked = |paths: LocalOrder| {
        let start = candidate(paths[0]).start;
        let end = candidate(*paths.last().unwrap()).end;
        Entity::Locked(
            Ends {
                start,
                end,
                reversible: false,
            },
            paths,
        )
    };
    let stroke = |fill, i| Entity::Stroke(candidate(line(fill, i)));
    for (fill, n) in [
        (Fill::Bridge, input.external.paths.len()),
        (Fill::InternalBridge, input.internal.paths.len()),
        (Fill::Sparse, input.sparse.chains.len()),
    ] {
        for i in 0..n {
            add(stroke(fill, i));
        }
    }
    let mut first = 0;
    for component in input
        .solids
        .paths
        .chunk_by(|a, b| same_surface(a, b, surfaces, slices))
    {
        if component[0].component.is_none() {
            // A projected raster may span separate islands. Keep its
            // original order within each island, even with no walls.
            let mut projected = std::collections::BTreeMap::<usize, LocalOrder>::new();
            for p in component {
                projected
                    .entry(slices.owner(p.points[0]))
                    .or_default()
                    .push(line(Fill::Solid, first));
                first += 1;
            }
            for group in projected.into_values() {
                add(locked(group));
            }
            continue;
        }
        if sortable(component) {
            for i in first..first + component.len() {
                add(stroke(Fill::Solid, i));
            }
            first += component.len();
            continue;
        }
        let group = solid_collection(component, first);
        first += component.len();
        add(locked(group));
    }
    let bottom = &input.bottom;
    if bottom.runs.is_empty() {
        for i in 0..bottom.segments.len() {
            add(stroke(Fill::Bottom, i));
        }
    } else {
        let mut start = 0;
        for pass in bottom.runs.chunk_by(|a, b| a.pass == b.pass) {
            add(locked(
                (start..start + pass.len())
                    .map(|i| line(Fill::Bottom, i))
                    .collect(),
            ));
            start += pass.len();
        }
    }
    let top = &input.top;
    if top_ends.is_empty() && gaps.top_count == 0 {
        for i in 0..top.segments.len() {
            add(stroke(Fill::Top, i));
        }
    } else {
        let mut passes = vec![Vec::new(); top_ends.len()];
        monotonic::visit(
            [0, 0],
            top,
            top_ends,
            gaps,
            crate::skin::traversal::Opening::Studio(crossings),
            |i, p| {
                if let Some(i) = i {
                    passes[i].push(p);
                } else {
                    add(locked(vec![p]));
                }
            },
        );
        for pass in passes.into_iter().filter(|v| !v.is_empty()) {
            add(locked(pass));
        }
    }
    for (index, path) in ordinary.iter().enumerate().filter(|(_, p)| !p.thin_wall) {
        if path.from_loop {
            add(locked(vec![line(Fill::Gap, index)]));
        } else {
            // A width change ends an independent extrusion path only on
            // open perimeter gaps. Loops and top residuals stay intact.
            for run in open_gap_runs(index, &path.widths_um) {
                add(Entity::Stroke(candidate(run)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipped_siblings_share_one_tour_but_adjacent_surfaces_stay_independent() {
        let path = |id, x| SolidPath {
            component: Some(id),
            pass: id,
            vertical: false,
            monotonic: false,
            from_loop: false,
            points: vec![[x, 0], [x, 600]],
            width_um: 420,
            widths_um: vec![420],
            floating: vec![false],
        };
        // One two-stroke clip and its one-stroke sibling, then a different
        // surface. Draft component IDs can outlive deleted or joined rows.
        let mut paths = [
            path(7, 0),
            path(7, 3000),
            path(9, 900),
            path(10, 1600),
            path(11, 1200),
        ];
        let surfaces = [7..10, 10..12];
        use pipeline::Stage;
        let rectangle = |min, max| vec![[min, -100], [max, -100], [max, 700], [min, 700]];
        let slices = super::super::ChainIslands
            .run(&vec![rectangle(-100, 3200), rectangle(4000, 4700)])
            .unwrap();
        assert!(!same_surface(&paths[0], &path(9, 4100), &surfaces, &slices));
        let counts = |s: &[std::ops::Range<usize>]| {
            paths
                .chunk_by(|a, b| same_surface(a, b, s, &slices))
                .map(<[_]>::len)
                .collect::<Vec<_>>()
        };
        assert_eq!(counts(&surfaces), [3, 2]);
        assert_eq!(counts(&[]), [2, 1, 1, 1]);
        let line = |index| LocalPath::Line {
            fill: Fill::Solid,
            index,
            reverse: false,
        };
        let tour = solid_collection(&paths[..3], 20);
        assert_eq!(tour[1], line(22)); // middle opening regardless of tour direction
        for path in &mut paths {
            path.vertical = true;
        }
        assert_eq!(
            solid_collection(&paths[..3], 20),
            [line(20), line(21), line(22)]
        );
    }

    #[test]
    fn open_gap_runs_recover_seed_order_before_a_shared_entry_is_chosen() {
        let runs: Vec<_> = open_gap_runs(7, &[400, 400, 430, 460, 460, 400]).collect();
        let run = |from, to| LocalPath::GapRun { index: 7, from, to };
        // At vertex 3 either of the two adjacent runs could be first.
        // Present the original directed list, retaining every edge.
        assert_eq!(runs, [run(6, 5), run(5, 3), run(3, 2), run(2, 0)]);
        assert_eq!(open_gap_runs(7, &[420; 3]).collect::<Vec<_>>(), [run(3, 0)]);
        assert!(open_gap_runs(7, &[]).next().is_none());
    }

    #[test]
    fn transverse_passes_can_turn_without_unlocking_a_concentric_inset() {
        let row = SolidPath {
            component: Some(0),
            pass: 0,
            vertical: true,
            monotonic: false,
            from_loop: false,
            points: vec![[0, 0], [1000, 0]],
            width_um: 420,
            widths_um: vec![],
            floating: vec![false],
        };
        let mut paths = [row.clone(), row];
        assert!(sortable(&paths));
        paths[1].monotonic = true;
        assert!(!sortable(&paths));
        paths[1].monotonic = false;
        paths[1].pass = 1;
        assert!(!sortable(&paths));
        paths[1].pass = 0;
        paths[0].from_loop = true;
        assert!(!sortable(&paths));
        paths[0].from_loop = false;
        paths[0].widths_um.push(420);
        assert!(!sortable(&paths));
    }
}
