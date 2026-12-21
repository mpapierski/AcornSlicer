// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, Layer::make_slices,
//! PerimeterGenerator::traverse_loops, GCode::process_layer and
//! GCode::extrude_infill (Bambu Lab, Prusa Research and contributors).
//! Resolve slice order before looking at seams or deposited geometry.
mod chain;
mod fills;
mod index;
use super::{Candidate, LocalOrder, LocalPath, RoutingInput, squared};
use crate::{Point, Regions, WallNesting, WallPaths, WallStart, geometry, stages::Normalize};
use chain::Ends;
use pipeline::{Artifact, Result, Stage};

#[derive(Hash)]
pub struct IslandOrder {
    /// Slice contours in visit order. The first vertex is the ordering point.
    pub contours: Regions,
    tests: Vec<Bounds>,
}

#[derive(Hash)]
struct Bounds {
    index: usize,
    min: Point,
    max: Point,
}

impl IslandOrder {
    fn owner(&self, p: Point) -> usize {
        // Test the smallest containing box first. This finds a separate
        // island inside a hole before the contour surrounding the hole.
        for b in &self.tests {
            if (0..2).all(|a| b.min[a] <= p[a] && p[a] < b.max[a])
                && geometry::contains(&self.contours[b.index], p)
            {
                return b.index;
            }
        }
        // Like Studio, keep unassigned entities together at the end.
        self.contours.len()
    }
}

#[derive(Hash)]
pub(crate) struct ChainIslands;
impl Stage for ChainIslands {
    type Input = Regions;
    type Output = IslandOrder;
    const NAME: &'static str = "Island order";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Chain slice contours before walls and fill".into()
    }
    fn run(&self, regions: &Regions) -> Result<IslandOrder> {
        let mut rings = geometry::scan_contours(regions)?;
        rings.retain(|r| geometry::twice_area(r) > 0);
        let anchors: Vec<_> = rings.iter().map(|r| Ends::point(r[0])).collect();
        let contours: Regions = chain::order(&anchors, None)
            .into_iter()
            .map(|(i, _)| std::mem::take(&mut rings[i]))
            .collect();
        let mut tests = Vec::with_capacity(contours.len());
        for (index, ring) in contours.iter().enumerate() {
            let mut min = ring[0];
            let mut max = min;
            for p in ring {
                for a in 0..2 {
                    min[a] = min[a].min(p[a]);
                    max[a] = max[a].max(p[a]);
                }
            }
            tests.push(Bounds { index, min, max });
        }
        tests.sort_by_key(|b| i128::from(b.max[0] - b.min[0]) * i128::from(b.max[1] - b.min[1]));
        Ok(IslandOrder { contours, tests })
    }
    fn bytes(out: &IslandOrder) -> usize {
        Normalize::bytes(&out.contours) + out.tests.capacity() * size_of::<Bounds>()
    }
}

enum Perimeter {
    Loop(usize),
    Thin(Candidate),
}

struct Thin {
    path: Candidate,
    anchor: Option<Point>,
}

impl Thin {
    fn ends(&self) -> Ends {
        self.anchor
            .map_or_else(|| Ends::stroke(self.path), Ends::point)
    }
}

#[derive(Default)]
struct Island {
    roots: Vec<usize>,
    thin: Vec<Thin>,
    fills: Vec<fills::Entity>,
}

impl Island {
    // Thin walls join the outermost sibling list. Studio seeds this
    // search at the more distant corner from the last thin wall.
    fn origin(&self, walls: &WallPaths, center: Point) -> Point {
        let Some(last) = self.thin.last() else {
            return center;
        };
        let mut points = self.roots.iter().flat_map(|&i| &walls.loops[i].points);
        let Some(&first) = points.next() else {
            return center;
        };
        let (mut lo, mut hi) = (first, first);
        for p in points {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(p[axis]);
                hi[axis] = hi[axis].max(p[axis]);
            }
        }
        let start = last.ends().start;
        if squared(lo, start) < squared(hi, start) {
            hi
        } else {
            lo
        }
    }

    fn emit(
        self,
        tree: &WallNesting,
        walls: &WallPaths,
        starts: &[WallStart],
        center: Point,
        order: &mut LocalOrder,
        mut last: Option<Point>,
    ) -> Option<Point> {
        let mut perimeter = vec![];
        if tree.nodes.is_empty() {
            // Fragmentation or incomplete containment. Keep every loop.
            let mut ids = self.roots;
            ids.sort_by_key(|&i| std::cmp::Reverse(walls.loops[i].depth));
            perimeter.extend(ids.into_iter().map(Perimeter::Loop));
            perimeter.extend(self.thin.into_iter().map(|t| Perimeter::Thin(t.path)));
        } else {
            visit(
                tree,
                walls,
                &self.roots,
                &self.thin,
                self.origin(walls, center),
                center,
                &mut perimeter,
            );
        }
        for item in perimeter {
            let (path, exit) = match item {
                Perimeter::Loop(index) => (
                    LocalPath::Wall {
                        index,
                        seam: starts[index].edge,
                    },
                    starts[index].exit,
                ),
                Perimeter::Thin(c) => (c.path, c.end),
            };
            order.push(path);
            last = Some(exit);
        }
        let ends: Vec<_> = self.fills.iter().map(fills::Entity::ends).collect();
        for (index, reverse) in chain::order(&ends, last) {
            last = Some(self.fills[index].append(reverse, order));
        }
        last
    }
}

// Price siblings at the original loop openings. A seam edit changes their
// deposited endpoints but never their winding or nesting.
fn visit(
    tree: &WallNesting,
    walls: &WallPaths,
    siblings: &[usize],
    thin: &[Thin],
    origin: Point,
    center: Point,
    out: &mut Vec<Perimeter>,
) {
    let ends: Vec<_> = siblings
        .iter()
        .map(|&i| Ends::point(walls.loops[i].points[0]))
        .chain(thin.iter().map(Thin::ends))
        .collect();
    for (slot, reverse) in chain::order(&ends, Some(origin)) {
        let Some(&i) = siblings.get(slot) else {
            let t = &thin[slot - siblings.len()];
            let mut c = t.path;
            if reverse && t.anchor.is_none() {
                c.reverse();
            }
            out.push(Perimeter::Thin(c));
            continue;
        };
        let node = &tree.nodes[i];
        if node.hole {
            out.push(Perimeter::Loop(i));
        }
        // PerimeterGenerator::traverse_loops resets zero at each
        // recursion. Only the outer list may contain thin walls.
        visit(tree, walls, &node.children, &[], center, center, out);
        if !node.hole {
            out.push(Perimeter::Loop(i));
        }
    }
}

impl Ends {
    fn stroke(c: Candidate) -> Self {
        Self {
            start: c.start,
            end: c.end,
            reversible: true,
        }
    }
}

type TopInputs = (Artifact<Vec<usize>>, Artifact<Vec<crate::TopRowVisit>>);
// VariableWidth.cpp creates a closed ExtrusionLoop before GCode::extrude_loop
// selects the deposited opening. Keep only the pre-split point used by
// ShortestPath.cpp, keyed by ordinary gap index. Top residuals stay locked.
pub(crate) type LoopAnchors = std::collections::BTreeMap<usize, Point>;
pub(crate) fn loop_anchors(raw: &crate::GapPaths) -> LoopAnchors {
    raw.paths[..raw.paths.len() - raw.top_count]
        .iter()
        .enumerate()
        .filter(|(_, p)| p.from_loop)
        .map(|(index, p)| (index, p.points[0]))
        .collect()
}

type FillSources = (Artifact<Vec<std::ops::Range<usize>>>, Artifact<LoopAnchors>);
type FillInputs = (Artifact<TopInputs>, Artifact<FillSources>);

#[derive(Hash)]
pub(crate) struct Order {
    /// PrintObject shifts the mesh by its bounding-box centre before
    /// traversal. Keep our paths in source coordinates and translate
    /// the search origin instead. Plate placement is independent.
    pub center: Point,
}
impl Stage for Order {
    type Input = (
        Artifact<RoutingInput>,
        Artifact<(Artifact<FillInputs>, Artifact<IslandOrder>)>,
    );
    type Output = LocalOrder;
    const NAME: &'static str = "Order paths";
    const VERSION: u32 = 11;
    fn settings(&self) -> String {
        format!(
            "Studio · nested walls from mesh centre ({}, {}) µm · monotonic search · solid surface groups · chain per island",
            self.center[0], self.center[1]
        )
    }
    fn run(&self, (base, layout): &Self::Input) -> Result<LocalOrder> {
        let (input, positions) = &**base;
        let (tree, starts) = &**positions;
        let (fills, slices) = &**layout;
        let (top, sources) = &**fills;
        let mut islands: Vec<Island> = (0..=slices.contours.len())
            .map(|_| Island::default())
            .collect();
        let walls = &input.walls;
        let add_root = |i: usize| {
            islands[slices.owner(walls.loops[i].points[0])]
                .roots
                .push(i)
        };
        if tree.nodes.is_empty() {
            (0..walls.loops.len()).for_each(add_root);
        } else {
            tree.roots.iter().copied().for_each(add_root);
        }
        fills::assign(input, starts, &top.0, &top.1, sources, slices, &mut islands)?;
        let mut order = vec![];
        let mut last = None;
        for island in islands {
            last = island.emit(tree, walls, starts, self.center, &mut order, last);
        }
        Ok(order)
    }
    fn bytes(order: &LocalOrder) -> usize {
        super::OrderPaths::bytes(order)
    }
}
