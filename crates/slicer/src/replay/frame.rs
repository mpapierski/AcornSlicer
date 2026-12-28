//! The printer's own lines around the layers have to be there, in this order and at these places.
use crate::gcode::{Frame, Place, PrinterLine};
use crate::procedures::{HookKind, ScheduledCall};
use std::collections::BTreeMap;

pub(super) struct Lines<'a> {
    lines: std::slice::Iter<'a, PrinterLine>,
    /// How many moves come before each layer.
    layers: &'a BTreeMap<usize, usize>,
    after: Option<(HookKind, usize)>,
    departed: bool,
    /// Nothing moves after the last path.
    stays: bool,
}

impl<'a> Lines<'a> {
    pub fn new(lines: &'a [PrinterLine], layers: &'a BTreeMap<usize, usize>, stays: bool) -> Self {
        Self { lines: lines.iter(), layers, after: None, departed: false, stays }
    }

    /// The procedure that the listing has last.
    pub fn after(&mut self, call: ScheduledCall) {
        self.after = Some((call.kind, call.occurrence));
    }

    /// The layer goes on with more than what pulls the filament.
    pub fn leave(&mut self) {
        self.after = None;
    }

    /// The nozzle leaves the last path. Whether it only begins to.
    pub fn departs(&mut self) -> bool {
        !std::mem::replace(&mut self.departed, true)
    }

    /// Whether the line comes next, after so many moves. `complete` is after all paths.
    pub fn accepts(&mut self, frame: Frame, line: &str, moves: usize, complete: bool) -> bool {
        let Some(next) = self.lines.next() else { return false };
        (next.frame, next.text.as_str()) == (frame, line)
            && match next.place {
                Place::After(kind, i) => self.after == Some((kind, i)) && !self.departed,
                Place::Paths(i) => self.layers.get(&i).map_or(complete, |&before| {
                    // Nothing of the next layer is there yet.
                    moves == before && self.after.is_none_or(|(_, layer)| layer < i)
                }),
                Place::Departure => complete && self.departed != self.stays,
            }
    }

    pub fn is_complete(&self) -> bool {
        self.lines.len() == 0
    }
}
