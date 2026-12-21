// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillRectilinear.cpp, connect_segment_intersections_by_contours,
//! overlap_bottom/top and connect_monotonic_regions (Bambu Lab and contributors).
//! For a disconnected top raster, links order strokes but never extrude a turn.
use crate::{Ring, Segment};

#[derive(Hash)]
pub(super) enum Neighbors {
    /// Pairs of local row indices in scan order, including an empty graph.
    Contours(Vec<[usize; 2]>),
    /// The clipper and the contour walk disagreed on a row's crossing count.
    Intervals,
}

impl Neighbors {
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Contours(edges) => edges.capacity() * size_of::<[usize; 2]>(),
            Self::Intervals => 0,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Range(Option<(usize, usize)>);
impl Range {
    fn include(&mut self, i: usize) {
        let (lo, hi) = self.0.get_or_insert((i, i));
        *lo = (*lo).min(i);
        *hi = (*hi).max(i);
    }
}

/// Walk consecutive crossings on each inner ring. The caller chooses
/// whether the identity is a clipped row or a particular endpoint on it.
fn walk(
    inner: &[Ring],
    rows: &[Segment],
    vertical: bool,
    mut identify: impl FnMut(usize, i128, i128) -> Option<usize>,
    mut connect: impl FnMut(usize, usize),
) -> Option<()> {
    let along = usize::from(vertical);
    let across = 1 - along;
    let mut scans: Vec<_> = rows.iter().map(|r| r[0][across]).collect();
    scans.dedup();
    for ring in inner {
        let mut first = None;
        let mut last = None;
        // Consecutive hits in winding order are the nearest intersections
        // by edge count. A return to the same scan blocks that direction.
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let (x, y) = (a[across], b[across]);
            if x == y {
                continue;
            }
            let lo = scans.partition_point(|&v| v < x.min(y));
            let hi = scans.partition_point(|&v| v <= x.max(y));
            for k in lo..hi {
                let v = scans[if x < y { k } else { hi - 1 - (k - lo) }];
                // Count a vertex once, ignoring touches at a local extremum.
                if v == y {
                    continue;
                }
                if v == x {
                    let before = ring[(i + ring.len() - 1) % ring.len()][across];
                    if before == x || (before < x) == (y < x) {
                        continue;
                    }
                }
                let den = i128::from(x.abs_diff(y));
                let at = i128::from(a[along]) * den
                    + i128::from(v.abs_diff(x)) * i128::from(b[along] - a[along]);
                let row = rows
                    .partition_point(|[_, q]| (q[across], i128::from(q[along]) * den) < (v, at));
                if row == rows.len()
                    || rows[row][0][across] != v
                    || i128::from(rows[row][0][along]) * den > at
                {
                    return None;
                }
                let row = identify(row, at, den)?;
                first.get_or_insert(row);
                if let Some(prev) = last.replace(row) {
                    connect(prev, row);
                }
            }
        }
        if let (Some(a), Some(b)) = (first, last) {
            connect(a, b);
        }
    }
    Some(())
}

/// FillRectilinear.cpp, pinch_contours_insert_phony_outer_intersections.
/// An intact outer stroke can contain multiple inner intervals. Split only
/// where both facing endpoints lack a same-line contour return. The midpoint
/// belongs to both halves, so no length is added to or removed from the row.
pub(super) fn split_pinches(
    inner: &[Ring],
    core: &[Segment],
    rows: &mut Vec<Segment>,
    pairs: &mut Vec<std::ops::Range<usize>>,
    vertical: bool,
    first_scan: i64,
) {
    let along = usize::from(vertical);
    let across = 1 - along;
    let endpoints = core.as_flattened();
    let mut seen = vec![false; endpoints.len()];
    let mut returns = vec![None; endpoints.len()];
    let traced = walk(
        inner,
        rows,
        vertical,
        |row, at, den| {
            // Clipper projects a rational edge hit onto the integer grid.
            // Only a unique endpoint inside its quantization cell can own it.
            let span = &pairs[row];
            let (lo, hi) = (2 * span.start, 2 * span.end);
            let projected = |p: &crate::Point| i128::from(p[along]) * den;
            let index = lo + endpoints[lo..hi].partition_point(|p| projected(p) <= at - den);
            if index == hi
                || projected(&endpoints[index]) >= at + den
                || (index + 1 < hi && projected(&endpoints[index + 1]) < at + den)
                || seen[index]
            {
                return None;
            }
            seen[index] = true;
            Some(index)
        },
        |i, j| {
            let (a, b) = (i.min(j), i.max(j));
            if endpoints[a][across] == endpoints[b][across] {
                // Check the direction of the return before its quality.
                // A notch turning back on this line is not a pinch.
                if !a.is_multiple_of(2) {
                    returns[a] = Some(b);
                }
                if b.is_multiple_of(2) {
                    returns[b] = Some(a);
                }
            }
        },
    );
    // A tangent or a collapsed pair can prevent one-to-one assignment.
    // Keep the original pass intact if the winding cannot be reconciled.
    if traced.is_none() || seen.contains(&false) {
        return;
    }
    let mut cuts = vec![];
    for (row, span) in rows.iter().zip(pairs.iter()) {
        // Studio begins at vline 1, including empty scans in the grid.
        if row[0][across] == first_scan {
            continue;
        }
        for j in span.start + 1..span.end {
            let (a, b) = (2 * j - 1, 2 * j);
            match (returns[a], returns[b]) {
                (Some(i), Some(k)) if i == b && k == a => continue,
                (None, None) => {}
                _ => return, // A return skipping another crossing is ambiguous.
            }
            let mut mid = endpoints[a];
            mid[along] = ((i128::from(mid[along]) + i128::from(endpoints[b][along])) / 2) as i64;
            if mid == endpoints[a] || mid == endpoints[b] {
                return;
            }
            cuts.push((j, mid));
        }
    }
    if cuts.is_empty() {
        return;
    }
    let mut split = Vec::with_capacity(rows.len() + cuts.len());
    let mut spans = Vec::with_capacity(split.capacity());
    let mut cuts = cuts.into_iter().peekable();
    for (&[mut start, end], span) in rows.iter().zip(pairs.iter()) {
        let mut first = span.start;
        while let Some((j, mid)) = cuts.next_if(|(j, _)| *j < span.end) {
            split.push([start, mid]);
            spans.push(first..j);
            (start, first) = (mid, j);
        }
        split.push([start, end]);
        spans.push(first..span.end);
    }
    *rows = split;
    *pairs = spans;
}

/// Rows are still sorted in positive object coordinates here. On a vertical
/// scan the caller reverses their storage to match Studio's rotated frame.
pub(super) fn neighbors(
    inner: &[Ring],
    rows: &[Segment],
    mut remaining: Vec<usize>,
    vertical: bool,
    pitch_nm: i64,
) -> Neighbors {
    let across = usize::from(!vertical);
    let mut spans = vec![[Range::default(); 2]; rows.len()];
    let connect = |i: usize, j: usize| {
        let (a, b) = (i.min(j), i.max(j));
        let delta = rows[b][0][across] - rows[a][0][across];
        if delta > 0 && delta <= (pitch_nm + 999) / 1000 {
            spans[a][1].include(b);
            spans[b][0].include(a);
        }
    };

    let traced = walk(
        inner,
        rows,
        vertical,
        |row, _, _| {
            remaining[row] = remaining[row].checked_sub(1)?;
            Some(row)
        },
        connect,
    );
    if traced.is_none() || remaining.iter().any(|&n| n != 0) {
        return Neighbors::Intervals;
    }

    // Studio includes every run between the lowest and highest neighbor
    // and symmetrizes connections, including runs spanning several inner pairs.
    let mut edges = vec![];
    for (i, [left, right]) in spans.into_iter().enumerate() {
        for (lo, hi) in [left.0, right.0].into_iter().flatten() {
            for j in lo..=hi {
                let (a, b) = (i.min(j), i.max(j));
                edges.push(if vertical {
                    [rows.len() - 1 - b, rows.len() - 1 - a]
                } else {
                    [a, b]
                });
            }
        }
    }
    edges.sort_unstable();
    edges.dedup();
    Neighbors::Contours(edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_scan_or_ambiguous_endpoint_keeps_the_original_stroke() {
        let inner = [0, 500].map(|x| vec![[x, -80], [x + 200, -80], [x + 200, 80], [x, 80]]);
        let original = [[-100, 0], [800, 0]];
        let split = |first, edge| {
            let core = [[[0, 0], [edge, 0]], [[500, 0], [700, 0]]];
            let mut rows = vec![original];
            let mut spans = std::iter::once(0..2).collect();
            split_pinches(&inner, &core, &mut rows, &mut spans, false, first);
            assert_eq!(spans.len(), rows.len());
            rows
        };
        assert_eq!(split(0, 200), [original]);
        assert_eq!(split(-400, 201), [original]);
        assert_eq!(
            split(-400, 200),
            [[[-100, 0], [350, 0]], [[350, 0], [800, 0]]]
        );
    }

    #[test]
    fn sloping_inner_contour_orders_rows_even_without_span_overlap() {
        let ring = vec![[-100, -100], [100, -100], [700, 500], [500, 500]];
        // Inner spans [0,200] and [400,600] share both contour edges.
        let rows = [[[-300, 0], [500, 0]], [[100, 400], [900, 400]]];
        let Neighbors::Contours(links) = neighbors(&[ring], &rows, vec![2, 2], false, 400000)
        else {
            panic!("both rows have a crossing pair");
        };
        assert_eq!(links, [[0, 1]]);
    }

    #[test]
    fn a_split_reverses_indices_with_the_vertical_raster() {
        let ring = vec![
            [-50, -100],
            [1050, -100],
            [1050, 500],
            [750, 500],
            [750, 200],
            [250, 200],
            [250, 500],
            [-50, 500],
        ];
        let rows = [
            [[-100, 0], [1100, 0]],
            [[-100, 400], [300, 400]],
            [[700, 400], [1100, 400]],
        ];
        let Neighbors::Contours(links) = neighbors(
            std::slice::from_ref(&ring),
            &rows,
            vec![2; 3],
            false,
            400000,
        ) else {
            panic!("horizontal split");
        };
        assert_eq!(links, [[0, 1], [0, 2]]);
        let transpose = |[x, y]: crate::Point| [y, x];
        let inner = [ring.into_iter().map(transpose).collect()];
        let Neighbors::Contours(links) = neighbors(
            &inner,
            &rows.map(|s| s.map(transpose)),
            vec![2; 3],
            true,
            400000,
        ) else {
            panic!("vertical merge");
        };
        assert_eq!(links, [[0, 2], [1, 2]]);
    }

    #[test]
    fn separate_contours_are_independent_and_a_missing_crossing_falls_back() {
        let inner = [-100, 300].map(|y| vec![[0, y], [500, y], [500, y + 200], [0, y + 200]]);
        let rows = [[[-50, 0], [550, 0]], [[-50, 400], [550, 400]]];
        assert!(
            matches!(neighbors(&inner,&rows,vec![2;2],false,400000), Neighbors::Contours(links) if links.is_empty())
        );
        assert!(matches!(
            neighbors(&inner[..1], &rows, vec![2; 2], false, 400000),
            Neighbors::Intervals
        ));
    }
}
