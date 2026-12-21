// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio 02.09.02.62, PrintObject::discover_sub_top_surfaces.
//! Only the pattern changes. Preserve complete internal islands and their
//! original holes, fitted widths, line phase and extrusion role.
use super::continuity::fitted_islands;
use crate::{
    Regions,
    geometry::{self, FinePolygons},
    stages::Normalize,
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage};

const TOP_EROSION_UM: f64 = 1500.;

#[derive(Hash)]
struct SubTop(i64);

impl Stage for SubTop {
    type Input = Option<(Artifact<Regions>, Artifact<Regions>)>;
    type Output = Regions;
    const NAME: &'static str = "Sub-top solids";

    fn settings(&self) -> String {
        format!(
            "Monotonic · next top survives 1.5 mm inset · {} µm pitch",
            self.0
        )
    }

    fn run(&self, pair: &Self::Input) -> Result<Regions> {
        let Some((solids, above)) = pair else {
            return Ok(vec![]);
        };
        let mut tops = vec![];
        for top in geometry::components(&geometry::normalize(above)?) {
            // Use the full footprint of every surviving top. In particular
            // the erosion core is not the mask for the overlap test.
            if !FinePolygons::new(&top).grow(-TOP_EROSION_UM)?.is_empty() {
                tops.extend(top);
            }
        }
        let mut out = vec![];
        if !tops.is_empty() {
            let mask = FinePolygons::new(&tops).safety()?;
            for island in fitted_islands(solids) {
                let overlap = FinePolygons::new(&island).intersection(&mask)?;
                // An opening is nonempty iff its erosion survives.
                if !overlap.is_empty() && !overlap.grow(-0.5 * self.0 as f64)?.is_empty() {
                    out.extend(island);
                }
            }
        }
        Ok(out)
    }

    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

pub(super) fn build(
    internal: &LayerPort<Regions>,
    top: &LayerPort<Regions>,
    pitch: [i64; 2],
) -> LayerPort<Regions> {
    let next = top.window(1..=1, Boundary::Empty).unwrap();
    internal
        .zip(&next)
        .derive("Sub-top candidates", |(solids, above)| {
            let top = above.at(1)?;
            (!solids.is_empty() && !top.is_empty()).then(|| (solids.clone(), top.clone()))
        })
        .map_first(SubTop(pitch[0]), SubTop(pitch[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ring;

    fn rect(x: i64, y: i64, right: i64, top: i64) -> Ring {
        vec![[x, y], [right, y], [right, top], [x, top]]
    }

    fn classify(solid: Regions, top: Regions) -> Regions {
        SubTop(400)
            .run(&Some((Artifact::new(solid), Artifact::new(top))))
            .unwrap()
    }

    #[test]
    fn one_broad_top_selects_the_whole_overlapping_island_with_its_hole() {
        let outer = rect(0, 0, 12000, 7000);
        let mut hole = rect(2000, 2000, 4000, 4000);
        hole.reverse();
        let other = rect(15000, 0, 23000, 7000);
        let solid = vec![other, outer.clone(), hole.clone()];
        let top = vec![rect(11500, 1000, 15100, 6000)];
        // 500 µm at the full edge counts. The 100 µm graze over the
        // neighbouring island does not. Neither touches the eroded core.
        assert_eq!(classify(solid, top), vec![outer, hole]);
    }

    #[test]
    fn a_sliver_an_empty_hole_and_a_touch_do_not_claim_solids() {
        let solid = vec![rect(0, 0, 10000, 10000)];
        let mut hole = rect(-100, -100, 10100, 10100);
        hole.reverse();
        for top in [
            vec![rect(0, 0, 10000, 2900)],
            vec![rect(-5000, -5000, 15000, 15000), hole],
            vec![rect(10000, 0, 15000, 10000)],
        ] {
            assert!(classify(solid.clone(), top).is_empty());
        }
        assert!(SubTop(400).run(&None).unwrap().is_empty());
    }
}
