// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62 (Bambu Lab, Prusa Research
//! and contributors), PerimeterGenerator.cpp
//! (traverse_loops), GCode.cpp (islands) and ShortestPath.cpp
//! (chain_extrusion_entities). Studio can ignore a loop reversal because
//! the endpoints coincide. Here seam gaps make the links directed. Our
//! bounded subset search prices every exit -> entry, including both
//! neighbours, without flipping walls or changing the winning fill route.
use super::{Candidate, EXACT_LIMIT, LocalPath, WallNesting, exact, travel_length};

pub(super) fn refine(paths: &mut [Candidate], tree: &WallNesting) {
    let last = paths.len() - 1;
    let mut i = 1;
    while i < last {
        if !matches!(paths[i].path, LocalPath::Wall { .. }) {
            i += 1;
            continue;
        }
        let mut start = i;
        while i < last && matches!(paths[i].path, LocalPath::Wall { .. }) {
            i += 1;
        }
        // Keep all fill and both oriented visit endpoints fixed. Overlap
        // windows so that walls on opposite sides of a cut can still swap.
        while i - start >= 2 {
            let end = (start + EXACT_LIMIT).min(i);
            optimize(&mut paths[start - 1..=end], tree);
            if end == i {
                break;
            }
            start += EXACT_LIMIT / 2;
        }
    }
}

// Return the mask of walls in this subtree that belong to this window.
// Walk through absent ancestors too. A contour follows *all* descendants,
// a hole precedes them, even if a fixed anchor removed an intermediate wall.
pub(super) fn prerequisites(
    index: usize,
    tree: &WallNesting,
    window: &[Candidate],
    required: &mut [usize],
) -> usize {
    let node = &tree.nodes[index];
    let mut descendants = 0;
    for &child in &node.children {
        descendants |= prerequisites(child, tree, window, required);
    }
    let Some(i) = window
        .iter()
        .position(|p| matches!(p.path, LocalPath::Wall { index: j, .. } if index == j))
    else {
        return descendants;
    };
    if node.hole {
        for (j, mask) in required.iter_mut().enumerate() {
            if descendants & (1 << j) != 0 {
                *mask |= 1 << i;
            }
        }
    } else {
        required[i] = descendants;
    }
    descendants | (1 << i)
}

fn optimize(span: &mut [Candidate], tree: &WallNesting) {
    let n = span.len() - 2;
    let mut required = [0; EXACT_LIMIT];
    let mut fallback = vec![];
    for &root in &tree.roots {
        let members = prerequisites(root, tree, &span[1..=n], &mut required[..n]);
        // The depth-based fallback can place a contour before a hole
        // of equal depth. If a prerequisite comes later, either keep
        // that island's existing subsequence or restore tree order.
        if members.count_ones() >= 2
            && required[..n]
                .iter()
                .enumerate()
                .any(|(i, &mask)| members & (1 << i) != 0 && mask >= 1 << i)
        {
            fallback.push(members);
        }
    }
    if fallback.is_empty() {
        exact(span, &required);
        return;
    }
    // A conflict needs two walls in one island, hence at most four
    // independent choices in a window of nine. Masks always refer to
    // the original order, including after a trial wins.
    let original = span.to_vec();
    let mut trial = original.clone();
    let mut best = travel_length(span);
    for subset in 0..1 << fallback.len() {
        let mut deps = required;
        for (k, &members) in fallback.iter().enumerate() {
            if subset & (1 << k) == 0 {
                continue;
            }
            for (i, mask) in deps.iter_mut().enumerate() {
                if members & (1 << i) != 0 {
                    *mask = members & ((1 << i) - 1);
                }
            }
        }
        trial.copy_from_slice(&original);
        exact(&mut trial, &deps);
        let cost = travel_length(&trial);
        if best - cost > 1e-6 {
            span.copy_from_slice(&trial);
            best = cost;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fill, Point, Wall, WallPaths, WallStarts, nesting::NestWalls};
    use pipeline::Stage;

    fn rect(depth: u8, hole: bool, a: Point, b: Point) -> Wall {
        let mut points = vec![a, [b[0], a[1]], b, [a[0], b[1]]];
        if hole {
            points.reverse();
        }
        Wall {
            depth,
            width_um: 420,
            points,
        }
    }

    fn fixture(walls: &WallPaths, targets: &[Point]) -> (WallNesting, Vec<Candidate>) {
        let tree = NestWalls.run(walls).unwrap();
        let starts = WallStarts::from_targets(walls, &Default::default(), targets, 60).unwrap();
        let paths = starts
            .loops
            .iter()
            .enumerate()
            .map(|(index, start)| {
                assert_ne!(start.entry, start.exit);
                Candidate {
                    fixed_gap: false,
                    path: LocalPath::Wall {
                        index,
                        seam: start.edge,
                    },
                    start: start.entry,
                    end: start.exit,
                }
            })
            .collect();
        (tree, paths)
    }

    fn fill(x: i64) -> Candidate {
        Candidate {
            fixed_gap: false,
            path: LocalPath::Line {
                fill: Fill::Sparse,
                index: 0,
                reverse: true,
            },
            start: [x, 5000],
            end: [x - 200, 5000],
        }
    }

    #[test]
    fn gapped_holes_follow_their_insets_before_the_enclosing_contour() {
        let walls = WallPaths {
            loops: vec![
                rect(0, false, [0, 0], [60000, 10000]),
                rect(1, false, [400, 400], [59600, 9600]),
                rect(0, true, [9000, 3000], [11000, 7000]),
                rect(1, true, [8600, 2600], [11400, 7400]),
                rect(0, true, [39000, 3000], [41000, 7000]),
                rect(1, true, [38600, 2600], [41400, 7400]),
                rect(0, false, [-9000, 0], [-2000, 10000]),
                rect(1, false, [-8600, 400], [-2400, 9600]),
            ],
        };
        // Both smaller hole boundaries are closer on approach. Taking
        // either first would violate the direction of hole nesting.
        let (tree, w) = fixture(
            &walls,
            &[
                [60000, 5000],
                [60000, 5000],
                [11000, 5000],
                [11000, 5000],
                [41000, 5000],
                [41000, 5000],
                [-2000, 5000],
                [-2000, 5000],
            ],
        );
        assert_eq!((tree.roots.len(), tree.holes()), (2, 4));
        let original = [w[7], w[5], w[4], w[3], w[2], w[1], w[0], w[6], fill(58000)];
        let expected = [w[7], w[6], w[3], w[2], w[5], w[4], w[1], w[0], fill(58000)];
        let mut routed = original;
        refine(&mut routed, &tree);
        assert!(travel_length(&routed) < travel_length(&original) / 2.);
        let signature = |c: Candidate| (c.path, c.start, c.end);
        assert_eq!(routed.map(signature), expected.map(signature));
        refine(&mut routed, &tree);
        assert_eq!(routed.map(signature), expected.map(signature));
    }

    #[test]
    fn internal_link_can_outweigh_a_saving_at_the_boundaries() {
        let wall = |index, start, end| Candidate {
            fixed_gap: false,
            path: LocalPath::Wall { index, seam: 2 },
            start: [start, 5000],
            end: [end, 5000],
        };
        let left = wall(0, 90, 30);
        let a = wall(1, 100, 40);
        let b = wall(2, 30, -30);
        let original = [left, a, b, fill(-10)];
        // Swapping saves 40 µm at the boundaries but adds 120 µm inside.
        let mut paths = original;
        exact(&mut paths, &[0; EXACT_LIMIT]);
        assert_eq!(paths.map(|p| p.path), original.map(|p| p.path));
        paths.swap(1, 2);
        exact(&mut paths, &[0; EXACT_LIMIT]);
        assert_eq!(paths.map(|p| p.path), original.map(|p| p.path));

        // Distinct paths with coincident endpoints must not swap on a tie.
        paths[1] = wall(1, 30, -30);
        let tied = paths.map(|p| p.path);
        exact(&mut paths, &[0; EXACT_LIMIT]);
        assert_eq!(paths.map(|p| p.path), tied);
    }

    #[test]
    fn a_depth_fallback_can_keep_one_island_and_restore_another() {
        let walls = WallPaths {
            loops: vec![
                rect(0, false, [0, 0], [60000, 10000]),
                rect(0, true, [48000, 2000], [52000, 8000]),
                rect(0, false, [10000, 14000], [40000, 20000]),
                rect(0, true, [14000, 15000], [16000, 17500]),
                rect(0, false, [-5000, 0], [-3000, 10000]),
            ],
        };
        let (tree, w) = fixture(
            &walls,
            &[
                [0, 5000],
                [48000, 5000],
                [40000, 15000],
                [14000, 15000],
                [-3000, 5000],
            ],
        );
        let original = [w[4], w[2], w[0], w[1], w[3], fill(55000)];
        let mut paths = original;
        refine(&mut paths, &tree);
        assert!(travel_length(&paths) < travel_length(&original) * 0.6);
        assert_eq!(
            paths.map(|p| p.path),
            [w[4], w[0], w[3], w[2], w[1], fill(55000)].map(|p| p.path)
        );
    }

    #[test]
    fn overlapping_windows_repair_a_crossing_at_the_cut_and_stop_at_fill() {
        let count = EXACT_LIMIT + 4;
        let walls = WallPaths {
            loops: (0..count as i64)
                .map(|i| rect(0, false, [i * 3000, 0], [i * 3000 + 2000, 10000]))
                .collect(),
        };
        let (tree, mut ordered) = fixture(&walls, &vec![[0, 5000]; count]);
        ordered.insert(count - 2, fill(33000));
        let mut paths = ordered.clone();
        paths.swap(EXACT_LIMIT, EXACT_LIMIT + 1);
        let before = travel_length(&paths);
        refine(&mut paths, &tree);
        assert!(travel_length(&paths) < before);
        assert!(
            paths
                .iter()
                .map(|p| p.path)
                .eq(ordered.iter().map(|p| p.path))
        );
    }
}
