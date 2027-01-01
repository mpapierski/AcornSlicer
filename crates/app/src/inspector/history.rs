//! What the inspector tells about the preview before the shown one.
use super::causes::Causes;
use super::outputs::{Output, Place, layers_of, outputs, stages};
use super::procedures;
use slicer::{Branch, Fingerprint, LayerId, Report};
use std::collections::{HashMap, HashSet};

#[cfg(test)]
mod tests;

/// Keep only digests for comparison with the previous published preview.
/// Instance ID and layer index survive rebuilding a plan. Runtime node IDs do not.
#[derive(Default)]
pub(crate) struct Previous {
    objects: HashSet<mesh::ObjectId>,
    /// Digests of what the stages gave for each layer.
    digests: HashMap<Place, Vec<Fingerprint>>,
    pub(super) procedures: procedures::History,
    causes: Causes,
}

/// An output and the one before the last edits.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Comparison {
    /// None if there was no such stage or layer.
    pub before: Option<Fingerprint>,
    /// The edited settings behind it, or the first stage that ran on something new.
    pub reason: Option<String>,
}

impl Previous {
    /// What the inspector of the next preview tells about the one before it.
    pub(crate) fn capture(previous: Option<&Report>, next: &Report) -> Self {
        let Some(r) = previous else {
            return Self::default();
        };
        let mut digests = HashMap::new();
        let objects = r.plan.branches.iter().map(|b| b.id);
        for object in objects.clone().map(Some).chain([None]) {
            for (place, output) in outputs(r, object) {
                let own = match output {
                    Output::Feature(b, _) => Some(b.id),
                    // Others can be higher.
                    Output::View(view) => object.or(view.object()),
                    Output::Layers(_) | Output::Whole(_) => object,
                };
                let own = own.and_then(|id| r.plan.branches.iter().find(|b| b.id == id));
                let layers = match output {
                    Output::Whole(_) => 1,
                    _ => own.map_or(r.layers.len(), |b| layers_of(r, b)),
                };
                digests.insert(place, (0..layers).map(|i| output.digest(r, LayerId(i))).collect());
            }
        }
        Self {
            objects: objects.collect(),
            digests,
            procedures: procedures::History::capture(r),
            causes: Causes::new(r, next),
        }
    }

    /// What the previous preview had in place of an output, and why it differs or ran again. None
    /// if the object was not there.
    pub(super) fn compare(&self, r: &Report, b: &Branch, output: Output, id: LayerId) -> Option<Comparison> {
        let place = match output {
            Output::Feature(b, f) => Some(Place::Feature(b.id, f as usize)),
            Output::View(view) => {
                let same = |other: Output| matches!(other, Output::View(other) if other.is(view));
                let mut all = [Some(b.id), None].into_iter().flat_map(|object| stages(r, object));
                all.find(|(_, other)| same(*other)).map(|(place, _)| place)
            }
            Output::Layers(node) | Output::Whole(node) => {
                let same = |other| matches!(other, Output::Layers(other) | Output::Whole(other) if other.id == node.id);
                let mut all = [Some(b.id), None].into_iter().flat_map(|object| stages(r, object));
                all.find(|(_, other)| same(*other)).map(|(place, _)| place)
            }
        }?;
        // Else only one of the two previews printed each object by itself.
        let object = match place {
            Place::Plate(Some(object), ..) => object,
            _ => b.id,
        };
        if !self.objects.contains(&object) {
            return None;
        }
        let id = place.layer(id);
        let turned = [Some(object), None].map(|layers| place.for_layers_of(layers));
        let old = [place].into_iter().chain(turned).find_map(|place| self.digests.get_key_value(&place));
        let place = old.map_or(Some(place), |(&old, _)| place.compared(old))?;
        let before = old.and_then(|(_, digests)| digests.get(id.0)).copied();
        Some(Comparison { before, reason: self.causes.reason(place, id) })
    }
}
