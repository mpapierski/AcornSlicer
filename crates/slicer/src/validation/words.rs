//! Warnings in words: for the window, the command line and the reasons against a file.
use super::{Axis, SupportSettings, Validation, Warning, WarningKind};
use crate::{Plan, PrintPlan, Report};
use mesh::ObjectId;

impl WarningKind {
    /// What is behind others comes before them: the object itself, then its neighbours, its lines,
    /// and the ways between those. Notes are last.
    fn rank(self) -> u8 {
        use WarningKind::*;
        match self {
            ObjectOutside(_) => 0,
            InvalidSurface | UnbalancedShell => 1,
            Toolhead { .. } | Gantry { .. } => 2,
            ExtrusionOutside(_) | OutsidePrintableArea | ExcludedArea | OutsideToolReach | ParkOutside
            | UnslicedShell | MissingIsland | DetachedIsland | Cantilever => 3,
            TravelOutside(_) => 4,
            UnsupportedBridge | Nozzle { .. } => 5,
        }
    }
}

impl Validation {
    /// The warnings in the order to look at them.
    #[must_use]
    pub fn ranked(&self) -> Vec<&Warning> {
        let mut all: Vec<_> = self.warnings.iter().collect();
        all.sort_by_key(|warning| warning.kind.rank());
        all
    }

    /// The first reason against a file, in the words that the window has for it.
    pub(crate) fn refusal<'a>(
        &self,
        print: &PrintPlan,
        name: impl Fn(ObjectId) -> Option<&'a str>,
    ) -> Option<String> {
        let first = self.ranked().into_iter().find(|warning| !warning.kind.permits_export())?;
        let (what, meaning) = first.words(name);
        let mut text = what;
        let of_move = first.first_move.map(|i| print.moves[i].layer);
        if let Some(layer) = of_move.or(first.first_layer) {
            text += &format!(" · layer {}", layer.0 + 1);
        }
        if first.occurrences > 1 {
            text += &format!(" · {} times", first.occurrences);
        }
        Some(format!("{text}. {meaning}"))
    }
}

impl Plan {
    /// The name of an object on the plate.
    #[must_use]
    pub fn name(&self, id: ObjectId) -> Option<&str> {
        self.branches.iter().find(|branch| branch.id == id).map(|branch| &*branch.name)
    }
}

impl Report {
    /// What is wrong, and what that means.
    #[must_use]
    pub fn words(&self, warning: &Warning) -> (String, String) {
        warning.words(|id| self.plan.name(id))
    }
}

/// Where to look for lines that are not where the printer can go.
fn back(axis: Axis) -> &'static str {
    match axis {
        Axis::X | Axis::Y => "Move the object away from the edge, or make it smaller.",
        Axis::Z => "Make the object lower.",
    }
}

impl Warning {
    fn words<'a>(&self, name: impl Fn(ObjectId) -> Option<&'a str>) -> (String, String) {
        use WarningKind::*;
        let name = |id| name(id).unwrap_or("Object");
        let refused = |why: &str| {
            format!("{why} Bambu Studio refuses such a plate. Move the objects apart, or print them by layer.")
        };
        let (what, meaning) = match self.kind {
            ObjectOutside(axis) => (
                format!("larger than the printer in {axis:?}, or outside of it"),
                "Move it, or make it smaller.".into(),
            ),
            ExtrusionOutside(axis) => {
                (format!("lines beyond the range of the printer in {axis:?}"), back(axis).into())
            }
            TravelOutside(axis) => (
                format!("a way between lines goes beyond the range of the printer in {axis:?}"),
                back(axis).into(),
            ),
            OutsidePrintableArea => {
                ("lines or ways outside of the printable area".into(), "The view shows that area in green.".into())
            }
            ExcludedArea => (
                "on an area of the bed that has to stay free".into(),
                "The view shows such areas in red.".into(),
            ),
            OutsideToolReach => (
                "lines or ways where the active tool cannot go".into(),
                "The view shows its reach in amber. The tool can also have less height than the printer.".into(),
            ),
            ParkOutside => (
                "too high for the lift at the end".into(),
                "The nozzle has to go up after the print. Make the object or Park lift lower.".into(),
            ),
            InvalidSurface => (
                "the mesh has no surface, or broken faces".into(),
                "Parts of it can be missing in the print. Repair the model.".into(),
            ),
            UnbalancedShell => (
                "the mesh is not closed".into(),
                "Parts of it can be missing in the print. Repair the model.".into(),
            ),
            UnslicedShell => (
                "a part of the mesh lies between two layers".into(),
                "It is too thin for the layer height, and is not printed.".into(),
            ),
            MissingIsland => (
                "a region without a path".into(),
                "It is not printed. Most often it is too narrow for a line.".into(),
            ),
            DetachedIsland => (
                "paths begin in the air".into(),
                "Nothing is below them, and there are no supports yet.".into(),
            ),
            Cantilever => {
                let limit = f64::from(SupportSettings::default().max_cantilever_um) / 1000.;
                (
                    "lines go too far over air".into(),
                    format!("More than {limit} mm from what holds them, and there are no supports yet."),
                )
            }
            UnsupportedBridge => (
                "the end of a bridge has nothing below it".into(),
                "Bambu Studio prints such lines, too. Look whether they can hold.".into(),
            ),
            Toolhead { obstacle } => (
                format!("the head or the nozzle would hit {}", name(obstacle)),
                refused("The head needs room around a finished object."),
            ),
            Gantry { obstacle } => (
                format!("{} is in the way of the rods or the lid", name(obstacle)),
                refused("It is finished, and too high for them."),
            ),
            Nozzle { obstacle } => (
                format!("the nozzle goes through {}", name(obstacle)),
                "Its way may cross the finished object. Bambu Studio does not look at such ways.".into(),
            ),
        };
        (format!("{} · {what}", name(self.object)), meaning)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate};
    use pipeline::LayerId;

    /// Each object has a place, and what is wrong with that comes before all that follows from it.
    #[test]
    fn the_reason_comes_before_what_follows_from_it() {
        use WarningKind::*;
        let object = Plate::default().add("plate", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
        let of = |kind| Warning { kind, object, first_move: None, first_layer: None, occurrences: 1 };
        let found = [
            UnsupportedBridge,
            TravelOutside(Axis::X),
            ExtrusionOutside(Axis::X),
            OutsidePrintableArea,
            Toolhead { obstacle: object },
            UnbalancedShell,
            ObjectOutside(Axis::X),
        ];
        let validation = Validation { warnings: found.map(of).to_vec() };
        let ranked: Vec<_> = validation.ranked().iter().map(|warning| warning.kind).collect();
        assert_eq!(ranked, [6, 5, 4, 2, 3, 1, 0].map(|i| found[i]));
        let refusal = validation.refusal(&PrintPlan::default(), |_| Some("plate"));
        assert_eq!(
            refusal.as_deref(),
            Some("plate · larger than the printer in X, or outside of it. Move it, or make it smaller.")
        );
        let often = Warning { first_layer: Some(LayerId(4)), occurrences: 3, ..of(DetachedIsland) };
        let refusal = Validation { warnings: vec![often] }.refusal(&PrintPlan::default(), |_| Some("plate"));
        assert!(refusal.unwrap().starts_with("plate · paths begin in the air · layer 5 · 3 times. Nothing"));
        // A note alone is no reason.
        let notes = Validation { warnings: vec![of(UnsupportedBridge)] };
        assert_eq!(notes.refusal(&PrintPlan::default(), |_| None), None);
    }
}
