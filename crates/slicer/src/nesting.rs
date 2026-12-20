// SPDX-License-Identifier: AGPL-3.0-only
//! Classic wall containment, adapted from Bambu Studio v02.09.02.62,
//! PerimeterGenerator.cpp (nest loops and traverse_loops). Inward
//! offsets shrink contours and grow holes. An island inside a hole
//! has its own depth-zero contour and is always a separate root.
use crate::{Point, WallPaths, geometry};
use pipeline::{Result, Stage};

#[derive(Default, Hash)]
pub struct WallNesting {
    /// Outer contours, smallest first for nested islands.
    pub roots: Vec<usize>,
    /// Outer wall indices including holes, in order of increasing area.
    boundaries: Vec<usize>,
    pub(crate) nodes: Vec<Loop>,
}

#[derive(Hash)]
pub(crate) struct Loop {
    pub children: Vec<usize>,
    pub hole: bool,
    min: Point,
    max: Point,
}

impl Loop {
    fn contains(&self, p: Point) -> bool {
        (0..2).all(|i| self.min[i] <= p[i] && p[i] <= self.max[i])
    }
}

impl WallNesting {
    pub fn holes(&self) -> usize {
        self.nodes.iter().filter(|w| w.hole).count()
    }

    pub(crate) fn island(&self, p: Point, walls: &WallPaths) -> Option<usize> {
        let boundary = self.boundaries.iter().find(|&&i| {
            self.nodes[i].contains(p) && geometry::contains(&walls.loops[i].points, p)
        })?;
        // A hole enclosing the point before any contour is a void.
        self.roots.iter().position(|i| i == boundary)
    }
}

#[derive(Hash)]
pub(crate) struct NestWalls;

impl Stage for NestWalls {
    type Input = WallPaths;
    type Output = WallNesting;
    const NAME: &'static str = "Wall nesting";

    fn settings(&self) -> String {
        "Group contours and holes by island and inset".into()
    }

    fn run(&self, walls: &WallPaths) -> Result<WallNesting> {
        let walls = &walls.loops;
        // Bound pairwise containment work on unusually fragmented slices.
        // Empty nesting leaves the original depth-based route available.
        if walls.len() > 1024 {
            return Ok(WallNesting::default());
        }
        let mut nodes = Vec::with_capacity(walls.len());
        let mut areas = Vec::with_capacity(walls.len());
        for wall in walls {
            let area = geometry::twice_area(&wall.points);
            if area == 0 {
                return Ok(WallNesting::default());
            }
            let mut min = wall.points[0];
            let mut max = min;
            for p in &wall.points {
                for i in 0..2 {
                    min[i] = min[i].min(p[i]);
                    max[i] = max[i].max(p[i]);
                }
            }
            nodes.push(Loop {
                children: vec![],
                hole: area < 0,
                min,
                max,
            });
            areas.push(area.abs());
        }
        let mut sorted: Vec<_> = (0..walls.len()).collect();
        sorted.sort_by_key(|&i| areas[i]);
        let boundaries = sorted
            .iter()
            .copied()
            .filter(|&i| walls[i].depth == 0)
            .collect();
        let mut roots = vec![];
        for (k, &i) in sorted.iter().enumerate() {
            let inner = &nodes[i];
            if !inner.hole && walls[i].depth == 0 {
                roots.push(i);
                continue;
            }
            // Smallest enclosing compatible ring. The strict area increase
            // guarantees an acyclic forest even for coincident offsets.
            let parent = sorted[k + 1..].iter().copied().find(|&j| {
                let outer = &nodes[j];
                let compatible = if inner.hole {
                    !outer.hole || walls[j].depth > walls[i].depth
                } else {
                    !outer.hole && walls[j].depth < walls[i].depth
                };
                compatible
                    && areas[j] > areas[i]
                    && outer.contains(inner.min)
                    && outer.contains(inner.max)
                    && geometry::contains(&walls[j].points, walls[i].points[0])
            });
            let Some(parent) = parent else {
                return Ok(WallNesting::default());
            };
            nodes[parent].children.push(i);
        }
        Ok(WallNesting {
            roots,
            boundaries,
            nodes,
        })
    }

    fn bytes(out: &WallNesting) -> usize {
        out.nodes.capacity() * size_of::<Loop>()
            + (out.roots.capacity()
                + out.boundaries.capacity()
                + out
                    .nodes
                    .iter()
                    .map(|n| n.children.capacity())
                    .sum::<usize>())
                * size_of::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Wall;

    fn rect(depth: u8, hole: bool, a: Point, b: Point) -> Wall {
        let mut points = vec![a, [b[0], a[1]], b, [a[0], b[1]]];
        if hole {
            points.reverse();
        }
        Wall {
            points,
            depth,
            width_um: 420,
        }
    }

    #[test]
    fn holes_grow_and_contours_shrink_around_a_separate_inner_island() {
        let walls = WallPaths {
            loops: vec![
                rect(0, false, [0, 0], [30000, 30000]),
                rect(0, true, [6000, 6000], [24000, 24000]),
                rect(0, false, [9000, 9000], [21000, 21000]),
                rect(1, false, [400, 400], [29600, 29600]),
                rect(1, true, [5600, 5600], [24400, 24400]),
                rect(1, false, [9400, 9400], [20600, 20600]),
            ],
        };
        let tree = NestWalls.run(&walls).unwrap();
        assert_eq!(tree.roots, [2, 0]);
        assert_eq!(tree.island([15000, 15000], &walls), Some(0));
        assert_eq!(tree.island([1000, 1000], &walls), Some(1));
        assert_eq!(tree.island([7000, 7000], &walls), None);
        assert_eq!(tree.island([-1000, 0], &walls), None);
        assert_eq!(tree.nodes[2].children, [5]);
        assert_eq!(tree.nodes[0].children, [3]);
        assert_eq!(tree.nodes[3].children, [4]);
        assert_eq!(tree.nodes[4].children, [1]);
        assert_eq!(tree.holes(), 2);
    }

    #[test]
    fn split_insets_share_the_contour_and_missing_parents_disable_grouping() {
        let mut walls = WallPaths {
            loops: vec![
                rect(0, false, [0, 0], [30000, 12000]),
                rect(1, false, [400, 400], [11000, 11600]),
                rect(1, false, [19000, 400], [29600, 11600]),
            ],
        };
        assert_eq!(NestWalls.run(&walls).unwrap().nodes[0].children, [1, 2]);
        walls.loops.remove(0);
        assert!(NestWalls.run(&walls).unwrap().roots.is_empty());
    }
}
