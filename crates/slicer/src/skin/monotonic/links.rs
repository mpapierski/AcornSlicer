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

/// Rows are still sorted in positive object coordinates here. On a vertical
/// scan the caller reverses their storage to match Studio's rotated frame.
pub(super) fn neighbors(
    inner: &[Ring],
    rows: &[Segment],
    mut remaining: Vec<usize>,
    vertical: bool,
    pitch_nm: i64,
) -> Neighbors {
    let along = usize::from(vertical);
    let across = 1 - along;
    let mut scans: Vec<_> = rows.iter().map(|r| r[0][across]).collect();
    scans.dedup();
    let mut spans = vec![[Range::default(); 2]; rows.len()];
    let mut connect = |i: usize, j: usize| {
        let (a, b) = (i.min(j), i.max(j));
        let delta = rows[b][0][across] - rows[a][0][across];
        if delta > 0 && delta <= (pitch_nm + 999) / 1000 {
            spans[a][1].include(b);
            spans[b][0].include(a);
        }
    };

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
                    || remaining[row] == 0
                {
                    return Neighbors::Intervals;
                }
                remaining[row] -= 1;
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
    if remaining.iter().any(|&n| n != 0) {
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
