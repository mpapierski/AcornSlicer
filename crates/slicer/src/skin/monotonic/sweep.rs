// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillMonotonicLineWGapFill and
//! extrusion_entities_append_paths_with_wipe (Bambu Lab and contributors).
//! Studio first assembles the top rows without gap paths. Its spacing
//! mask includes short zero-flow links, even if insertion of a gap will
//! later break that link. This pass never requests a machine movement.
use super::{Neighbors, TopRows};
use crate::{
    Segment,
    skin::traversal::{self, Opening},
};
use pipeline::{Artifact, Result, Stage};

#[derive(Clone, Copy, Hash)]
pub struct TopRowVisit {
    pub index: usize,
    pub reverse: bool,
}

#[derive(Hash)]
pub struct TopSweep {
    /// Studio's initial order before inserting the residual paths.
    pub order: Artifact<Vec<TopRowVisit>>,
    /// Zero-flow lines used exclusively for top residual subtraction.
    pub links: Artifact<Vec<Segment>>,
}

#[derive(Hash)]
pub(super) struct Sweep;

impl Stage for Sweep {
    type Input = TopRows;
    type Output = TopSweep;
    const NAME: &'static str = "Top spacing links";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Initial monotonic sweep · same pass · up to 3 line widths · zero flow".into()
    }

    fn run(&self, rows: &TopRows) -> Result<TopSweep> {
        let width = rows.lines.width_um;
        let mut order = Vec::with_capacity(rows.lines.segments.len());
        let mut links = vec![];
        let mut start = 0;
        let mut at = [0, 0];
        for (i, &end) in rows.island_ends.iter().enumerate() {
            let inner = &rows.crossings[start..end];
            let pass = traversal::schedule_rows(
                &rows.lines.segments[start..end],
                width,
                at,
                match &rows.neighbors[i] {
                    Neighbors::Contours(links) => Opening::Contours(inner, links),
                    Neighbors::Intervals => Opening::Studio(inner),
                },
            );
            // A layer can aggregate unrelated surfaces. Never clear a
            // pocket using a neighbour belonging to a different pass.
            for (step, (i, reverse)) in pass.into_iter().enumerate() {
                let index = start + i;
                let row = rows.lines.segments[index];
                let entry = row[usize::from(reverse)];
                if step != 0 && short_link([at, entry], width) {
                    links.push([at, entry]);
                }
                at = row[usize::from(!reverse)];
                order.push(TopRowVisit { index, reverse });
            }
            start = end;
        }
        Ok(TopSweep {
            order: Artifact::new(order),
            links: Artifact::new(links),
        })
    }

    fn bytes(out: &TopSweep) -> usize {
        out.order.capacity() * size_of::<TopRowVisit>()
            + out.links.capacity() * size_of::<Segment>()
    }
}

pub(crate) fn short_link([p, q]: Segment, width: i64) -> bool {
    let [x, y] = [0, 1].map(|i| i128::from(p[i]) - i128::from(q[i]));
    width > 0 && p != q && x * x + y * y <= (3 * i128::from(width)).pow(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InfillPaths;

    #[test]
    fn spacing_links_use_the_inclusive_euclidean_limit() {
        assert!(short_link([[0, 0], [756, 1008]], 420));
        assert!(!short_link([[0, 0], [756, 1009]], 420));
        assert!(!short_link([[0, 0], [0, 0]], 420));
    }

    #[test]
    fn spacing_links_follow_row_directions_and_stop_at_pass_boundaries() {
        let lines = vec![
            [[0, 0], [3000, 0]],
            [[0, 400], [3000, 400]],
            [[0, 800], [3000, 800]],
        ];
        let mut rows = TopRows {
            pinch_splits: 0,
            lines: Artifact::new(InfillPaths {
                width_um: 440,
                runs: vec![],
                segments: lines.clone(),
            }),
            crossings: Artifact::new(lines),
            island_ends: Artifact::new(vec![2, 3]),
            neighbors: Artifact::new(vec![
                Neighbors::Contours(vec![[0, 1]]),
                Neighbors::Contours(vec![]),
            ]),
        };
        let sweep = Sweep.run(&rows).unwrap();
        assert_eq!(sweep.order.len(), 3);
        assert_eq!(&**sweep.links, &[[[3000, 0], [3000, 400]]]);
        rows.island_ends = Artifact::new(vec![3]);
        rows.neighbors = Artifact::new(vec![Neighbors::Intervals]);
        let sweep = Sweep.run(&rows).unwrap();
        assert_eq!(sweep.links[1], [[0, 400], [0, 800]]);
        assert_eq!(rows.lines.segments.len(), 3);
    }
}
