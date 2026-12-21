//! Elephant-foot compensation applies to the contact layer only. Keep
//! the unmodified model available to the inter-layer exposure tests.
mod studio;
use crate::{
    Regions,
    geometry::{self, Insets},
    stages::Normalize,
};
use pipeline::{Artifact, Result, Stage};

#[derive(Hash)]
pub(crate) struct Compensate {
    pub distance_um: u32,
    pub width_um: u32,
    pub minimum_10nm: Option<i64>,
}

impl Stage for Compensate {
    type Input = Regions;
    type Output = Regions;
    const NAME: &'static str = "Footprint";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        format!(
            "First layer · {:.3} mm elephant-foot compensation · {:.3} mm line{}",
            f64::from(self.distance_um) / 1000.,
            f64::from(self.width_um) / 1000.,
            self.minimum_10nm
                .map(|d| format!(" · {:.3} mm minimum width", d as f64 / 100000.))
                .unwrap_or_default()
        )
    }

    fn run(&self, model: &Regions) -> Result<Regions> {
        if self.distance_um > self.width_um {
            return Err("Elephant-foot compensation exceeds first-layer line width".into());
        }
        if model.is_empty() || self.distance_um == 0 {
            return Ok(model.clone());
        }
        if let Some(minimum) = self.minimum_10nm {
            return studio::apply(model, minimum, self.distance_um);
        }
        let distance = i64::from(self.distance_um);
        let radius = i64::from(self.width_um.div_ceil(2));
        let mut original = Insets::new(model);
        let mut reduced = original.at(distance)?;
        if reduced.is_empty() {
            return Ok(model.clone());
        }

        // Protect narrow islands and necks locally. Which possible line
        // centres would disappear even after allowing for the requested
        // displacement? Two micrometres absorb offset rounding on curves.
        let before = original.at(radius)?;
        let after = Insets::new(&reduced).at(radius)?;
        if after.is_empty() {
            return Ok(model.clone());
        }
        let reachable = Insets::new(&after).at(-distance - 2)?;
        let lost = geometry::difference(&before, &reachable)?;
        if !lost.is_empty() {
            let protection = geometry::expand(&lost, radius + 2)?;
            reduced.extend(geometry::intersection(&protection, model)?);
            reduced = geometry::normalize(&reduced)?;
        }
        Ok(reduced)
    }

    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

/// Keep section precision through first-layer compensation. Only the
/// projected contour is used for display and coarse material queries.
#[derive(Hash)]
pub(crate) struct Contact(pub Compensate);

impl Stage for Contact {
    type Input = (Artifact<Regions>, Artifact<geometry::FineRegions>);
    type Output = Self::Input;
    const NAME: &'static str = Compensate::NAME;

    fn settings(&self) -> String {
        self.0.settings() + " · section samples"
    }

    fn run(&self, input: &Self::Input) -> Result<Self::Output> {
        if self.0.distance_um > self.0.width_um {
            return Err("Elephant-foot compensation exceeds first-layer line width".into());
        }
        let minimum = self.0.minimum_10nm.ok_or("Missing Classic contact width")?;
        if input.0.is_empty() || self.0.distance_um == 0 {
            return Ok(input.clone());
        }
        let fine = studio::native(&input.1, minimum, self.0.distance_um)?;
        let projection = studio::clean(&fine.polygons().into_regions()?)?;
        Ok((Artifact::new(projection), Artifact::new(fine)))
    }

    fn bytes(out: &Self::Output) -> usize {
        Normalize::bytes(&out.0) + out.1.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ring;

    fn rect(x: i64, y: i64, w: i64, h: i64) -> Ring {
        vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
    }

    const CORRECTION: Compensate = Compensate {
        distance_um: 150,
        width_um: 500,
        minimum_10nm: None,
    };

    #[test]
    fn contracts_outer_contours_and_enlarges_holes() {
        let mut hole = rect(2000, 2000, 4000, 4000);
        hole.reverse();
        let model = geometry::normalize(&[rect(0, 0, 8000, 8000), hole]).unwrap();
        let result = CORRECTION.run(&model).unwrap();
        let mut expanded = rect(1850, 1850, 4300, 4300);
        expanded.reverse();
        let expected = geometry::normalize(&[rect(150, 150, 7700, 7700), expanded]).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn retains_printable_islands_and_necks_without_adding_material() {
        let model = geometry::normalize(&[
            rect(0, 0, 4000, 4000),
            rect(6000, 0, 4000, 4000),
            rect(3990, 1700, 2020, 600),
            rect(12000, 0, 600, 3000),
        ])
        .unwrap();
        let result = CORRECTION.run(&model).unwrap();
        assert!(geometry::difference(&result, &model).unwrap().is_empty());
        assert_eq!(result[0][0], [150, 150]);
        let centres = Insets::new(&result).at(250).unwrap();
        assert_eq!(centres.len(), 2, "Two connected lobes and one thin island");
        assert!(
            geometry::difference(
                &[rect(4000, 1980, 2000, 40), rect(12280, 500, 40, 2000)],
                &centres
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn empty_or_entirely_thin_layers_are_preserved() {
        for model in [vec![], vec![rect(0, 0, 600, 4000)], vec![rect(0, 0, 200, 200)]] {
            assert_eq!(CORRECTION.run(&model).unwrap(), model);
        }
        let large = Compensate {
            distance_um: 501,
            ..CORRECTION
        };
        assert!(large.run(&vec![rect(0, 0, 4000, 4000)]).is_err());
    }
}
