// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, WallToolPaths::getRegionOrder
//! and FillFloatingConcentric::toplogic_sort_extruisons (Bambu Lab,
//! Prusa Research, Ultimaker and contributors).
use super::junctions::Pass;
use crate::{Point, bead::Sample};
use std::collections::{BTreeMap, BTreeSet};

fn distance2(a: Point, b: Point) -> i128 {
    i128::from(a[0] - b[0]).pow(2) + i128::from(a[1] - b[1]).pow(2)
}

// A neighbouring track one inset deeper waits for its outer neighbour.
// Odd centre beads can depend on regular lines but never block one.
// Index the original junctions, before subdivision or nozzle-width padding.
fn predecessors(lines: &[Pass]) -> Vec<Vec<usize>> {
    const DIAGONAL: f64 = 1.9;
    let max = lines
        .iter()
        .flat_map(|l| &l.samples)
        .map(|p| p.spacing)
        .fold(0., f64::max);
    let cell = (max * DIAGONAL).ceil().max(1.) as i64;
    let mut grid = BTreeMap::<(usize, i64, i64), Vec<(usize, Sample)>>::new();
    let mut result = vec![vec![]; lines.len()];
    // Junctions arrive in ascending inset order.
    for (i, line) in lines.iter().enumerate() {
        let mut before = BTreeSet::new();
        for &s in &line.samples {
            let [x, y] = s.p.map(|a| a.div_euclid(cell));
            if let Some(depth) = line.depth.checked_sub(1) {
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        if let Some(near) = grid.get(&(depth, x + dx, y + dy)) {
                            for &(j, t) in near {
                                let radius = (s.spacing + t.spacing) * 0.5 * DIAGONAL;
                                if (distance2(s.p, t.p) as f64) < radius * radius {
                                    before.insert(j);
                                }
                            }
                        }
                    }
                }
            }
            if !line.odd {
                grid.entry((line.depth, x, y)).or_default().push((i, s));
            }
        }
        result[i].extend(before);
    }
    result
}

/// Index permutation for the floating generator. Ordinary concentric
/// openings still see the unmodified inset traversal.
pub(super) fn floating(lines: &[Pass]) -> Vec<usize> {
    if lines.len() < 2 {
        return (0..lines.len()).collect();
    }
    let before = predecessors(lines);
    let mut seen = vec![false; lines.len()];
    // connectJunctions appends odd arms in quad order. Use the first
    // contributing site for the floating start and distance ties. Keep
    // trace order within one site and across loops or unknown visits.
    let mut sources: Vec<_> = (0..lines.len()).collect();
    for ranked in sources.split_mut(|&i| lines[i].arm_visit.is_none()) {
        for siblings in ranked.chunk_by_mut(|&a, &b| lines[a].depth == lines[b].depth) {
            siblings.sort_by_key(|&i| lines[i].arm_visit);
        }
    }
    let mut position = lines[sources[0]].samples[0].p;
    let mut order = Vec::with_capacity(lines.len());
    while order.len() < lines.len() {
        let i = sources
            .iter()
            .copied()
            .filter(|&i| !seen[i] && before[i].iter().all(|&j| seen[j]))
            .min_by_key(|&i| {
                let samples = &lines[i].samples;
                let start = samples[0].p;
                (
                    distance2(position, start),
                    start == samples.last().unwrap().p,
                )
            })
            .expect("dependencies point strictly to shallower insets");
        seen[i] = true;
        position = lines[i].samples.last().unwrap().p;
        order.push(i);
    }
    order
}
