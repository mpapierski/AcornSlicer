// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, GCode::Island::Region::append,
//! GCode::extrude_infill and VariableWidth.cpp (Bambu Lab, Prusa Research
//! and contributors). Flatten sortable strokes, preserve no_sort batches.
use super::{Candidate, Ends, Island, IslandOrder, LocalOrder, LocalPath, Thin, chain};
use crate::{
    Fill, Point, Segment, SolidPath, WallStart,
    classic::NativeRun,
    planning::{LayerPaths, monotonic},
};

pub(super) enum Entity {
    Stroke(Candidate),
    OpenGap(Candidate, NativeRun),
    Loop(Point, Candidate),
    Locked(Segment, LocalOrder),
}

impl Entity {
    // A native routing key must never select the owning slice or replace
    // the actual exit used to start the next island.
    fn start(&self) -> Point {
        match self {
            Self::Stroke(c) | Self::OpenGap(c, _) => c.start,
            Self::Loop(anchor, _) => *anchor,
            Self::Locked([start, _], _) => *start,
        }
    }

    pub(super) fn ends(&self) -> Ends {
        match self {
            Self::Stroke(c) => Ends::stroke(*c),
            Self::Loop(anchor, _) => Ends::point(*anchor),
            Self::OpenGap(_, run) => Ends::gap(*run),
            Self::Locked([start, end], _) => Ends::from_um(*start, *end, false),
        }
    }

    // ShortestPath::chain_extrusion_entities permits both directions in
    // search but clears the reversal bit for loops. Carry the actual exit
    // forward to the next island, never the projected search anchor.
    pub(super) fn append(&self, reverse: bool, order: &mut LocalOrder) -> Point {
        match self {
            Self::Stroke(c) | Self::OpenGap(c, _) => {
                let mut c = *c;
                if reverse {
                    c.reverse();
                }
                order.push(c.path);
                c.end
            }
            Self::Loop(_, c) => {
                order.push(c.path);
                c.end
            }
            Self::Locked([_, end], paths) => {
                debug_assert!(!reverse);
                order.extend_from_slice(paths);
                *end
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
fn open_gap_runs(index: usize, gap: &crate::GapPath) -> impl Iterator<Item = LocalPath> + '_ {
    let mut from = gap.widths_um.len();
    gap.width_runs().rev().map(move |run| {
        let to = from - run.len();
        let path = LocalPath::GapRun { index, from, to };
        from = to;
        path
    })
}

// Both lists are in Studio seed order. Pair by run, since fitting an
// open path can change its intermediate vertex indices.
fn visit_open_runs(
    index: usize,
    gap: &crate::GapPath,
    runs: Option<&[NativeRun]>,
    mut visit: impl FnMut(LocalPath, NativeRun),
) -> pipeline::Result<()> {
    let mut keys = runs.ok_or("Missing gap run anchors")?.iter();
    for path in open_gap_runs(index, gap) {
        visit(path, *keys.next().ok_or("Too few gap run anchors")?);
    }
    if keys.next().is_some() {
        return Err("Too many gap run anchors".into());
    }
    Ok(())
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
    sweep: &[crate::TopRowVisit],
    sources: &super::FillSources,
    slices: &IslandOrder,
    islands: &mut [Island],
) -> pipeline::Result<()> {
    let (surfaces, anchors) = sources;
    let anchor = |i| anchors.loop_anchor(i).ok_or("Missing gap loop anchor");
    let candidate = |p| Candidate::new(p, input, starts);
    let line = |fill, index| LocalPath::Line {
        fill,
        index,
        reverse: false,
    };
    let gaps = &input.gaps;
    let ordinary = &gaps.paths[..gaps.paths.len() - gaps.top_count];
    for (i, p) in ordinary.iter().enumerate().filter(|(_, p)| p.fill == crate::Fill::ThinWall) {
        let c = candidate(line(p.fill, i));
        let thin = Thin {
            path: c,
            anchor: p.from_loop.then(|| anchor(i)).transpose()?,
        };
        islands[slices.owner(thin.start())].thin.push(thin);
    }
    let mut add = |entity: Entity| islands[slices.owner(entity.start())].fills.push(entity);
    let locked = |paths: LocalOrder| {
        let start = candidate(paths[0]).start;
        let end = candidate(*paths.last().unwrap()).end;
        Entity::Locked([start, end], paths)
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
        monotonic::visit([0, 0], top, top_ends, gaps, Some(sweep), |i, p| {
            if let Some(i) = i {
                passes[i].push(p);
            } else {
                add(locked(vec![p]));
            }
        });
        for pass in passes.into_iter().filter(|v| !v.is_empty()) {
            add(locked(pass));
        }
    }
    for (index, path) in ordinary.iter().enumerate().filter(|(_, p)| p.fill != crate::Fill::ThinWall) {
        if path.from_loop {
            add(Entity::Loop(
                anchor(index)?,
                candidate(line(Fill::Gap, index)),
            ));
        } else {
            // A width change ends an independent extrusion path only on
            // open perimeter gaps. Loops and top residuals stay intact.
            visit_open_runs(index, path, anchors.open_runs(index), |run, native| {
                add(Entity::OpenGap(candidate(run), native));
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_search_uses_closed_anchor_but_deposits_the_directed_path() {
        let path = LocalPath::Line {
            fill: Fill::Gap,
            index: 0,
            reverse: false,
        };
        let printed = Candidate {
            path,
            start: [100, 0],
            end: [160, 0],
            fixed_gap: true,
        };
        let gap = Entity::Loop([1100, 0], printed);
        let other = Ends::from_um([500, 700], [1800, 700], true);
        // The clipped entry is closer, while the raw loop anchor is farther.
        // Pinned Studio reaches the point via its nominal reverse endpoint.
        let search = chain::order(&[gap.ends(), other], Some([0, 0]));
        assert_eq!(search, [(1, false), (0, true)]);
        let mut order = Vec::new();
        assert_eq!(gap.append(search[1].1, &mut order), [160, 0]);
        assert_eq!(order, [path]);
    }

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
        let gap = |widths_um: Vec<i64>| crate::GapPath {
            points: vec![[0, 0]; widths_um.len() + 1],
            fill: crate::Fill::Gap,
            from_loop: false,
            equal_width_breaks: vec![],
            widths_um,
        };
        let runs: Vec<_> = open_gap_runs(7, &gap(vec![400, 400, 430, 460, 460, 400])).collect();
        let run = |from, to| LocalPath::GapRun { index: 7, from, to };
        // At vertex 3 either of the two adjacent runs could be first.
        // Present the original directed list, retaining every edge.
        assert_eq!(runs, [run(6, 5), run(5, 3), run(3, 2), run(2, 0)]);
        assert_eq!(
            open_gap_runs(7, &gap(vec![420; 3])).collect::<Vec<_>>(),
            [run(3, 0)]
        );
        assert!(open_gap_runs(7, &gap(vec![])).next().is_none());
        let mut split = gap(vec![420; 3]);
        split.equal_width_breaks.push(1);
        assert_eq!(
            open_gap_runs(7, &split).collect::<Vec<_>>(),
            [run(3, 1), run(1, 0)]
        );
    }

    #[test]
    fn native_gap_split_changes_tie_order_without_moving_the_printed_joint() {
        // Three runs in a single gap. Only the distant width boundary
        // changes, by 10 nm. Studio's KD tree then visits the two ends
        // at (1, 0) mm in opposite order. The printed gap is unchanged.
        let gap = crate::GapPath {
            points: vec![[3000, 0], [1000, 0], [2000, -500], [2000, -1000]],
            widths_um: vec![421, 420, 420],
            equal_width_breaks: vec![2],
            fill: crate::Fill::Gap,
            from_loop: false,
        };
        let keys = |x| {
            let points = [[200000, -100000], [x, -50000], [100000, 0], [300000, 0]];
            std::array::from_fn::<_, 3, _>(|i| NativeRun {
                start: points[i],
                end: points[i + 1],
            })
        };
        let tour = |x| {
            let mut ends = vec![Ends::from_um([0, 3000], [1000, 3000], true)];
            visit_open_runs(4, &gap, Some(&keys(x)), |path, key| {
                let LocalPath::GapRun { from, to, .. } = path else {
                    unreachable!()
                };
                let candidate = Candidate {
                    start: gap.points[from],
                    end: gap.points[to],
                    path,
                    fixed_gap: false,
                };
                let run = Entity::OpenGap(candidate, key);
                ends.push(run.ends());
                assert_eq!(run.start(), gap.points[from]);
                let mut out = Vec::new();
                assert_eq!(run.append(false, &mut out), gap.points[to]);
                assert_eq!(run.append(true, &mut out), gap.points[from]);
                assert_eq!(
                    out,
                    [
                        path,
                        LocalPath::GapRun {
                            index: 4,
                            from: to,
                            to: from
                        }
                    ]
                );
            })
            .unwrap();
            chain::order(&ends, Some([0, 0]))
        };
        assert_eq!(tour(200000), [(2, true), (1, true), (3, true), (0, true)]);
        assert_eq!(
            tour(200001),
            [(3, false), (1, false), (2, false), (0, true)]
        );

        // A missing run, including an equal-width split, is an invalid
        // projection. Never truncate the ordered paths to fit the keys.
        let input = keys(200001);
        assert!(visit_open_runs(4, &gap, None, |_, _| {}).is_err());
        assert!(visit_open_runs(4, &gap, Some(&input[..2]), |_, _| {}).is_err());
        assert!(visit_open_runs(4, &gap, Some(&[input[0]; 4]), |_, _| {}).is_err());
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
