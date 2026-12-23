//! The lines around Studio's layers that are the same in every print. They have to be there,
//! in this order and at these places.
use crate::procedures::{HookKind, ScheduledCall};

enum Place {
    After(HookKind, usize),
    /// After the last path. Layers can follow that print nothing.
    Body,
    /// After the nozzle has left the last path.
    Departure,
}

const SCRIPT: [(&str, Place); 17] = {
    use HookKind::*;
    use Place::*;
    [
        ("; MACHINE_START_GCODE_END", After(MachineStart, 0)),
        (";VT0 H-1", After(FilamentStart, 0)),
        ("G90", After(FilamentStart, 0)),
        ("G21", After(FilamentStart, 0)),
        ("M83 ; use relative distances for extrusion", After(FilamentStart, 0)),
        ("M981 S1 P20000 ;open spaghetti detector", After(FilamentStart, 0)),
        ("; open powerlost recovery", After(LayerChange, 1)),
        ("M1003 S1", After(LayerChange, 1)),
        ("M976 S1 P1 ; scan model before printing 2nd layer", After(LayerChange, 1)),
        ("M400 P100", After(LayerChange, 1)),
        ("; close powerlost recovery", Body),
        ("M1003 S0", Body),
        ("M106 S0", Departure),
        ("M106 P2 S0", Departure),
        ("M981 S0 P20000 ; close spaghetti detector", Departure),
        ("; FEATURE: Custom", Departure),
        ("; MACHINE_END_GCODE_START", Departure),
    ]
};
/// Those that a single layer does not have.
const SECOND: std::ops::Range<usize> = 6..12;
/// Those of the scan.
const SCAN: std::ops::Range<usize> = 8..10;

pub(super) struct Lines {
    next: usize,
    layers: usize,
    after: Option<(HookKind, usize)>,
    departed: bool,
    /// Nothing moves after the last path.
    stays: bool,
    scans: bool,
}

impl Lines {
    pub fn new(layers: usize, stays: bool, scans: bool) -> Self {
        Self { next: 0, layers, after: None, departed: false, stays, scans }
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

    fn skip(&mut self) {
        if self.layers < 2 && self.next == SECOND.start {
            self.next = SECOND.end;
        }
        if !self.scans && self.next == SCAN.start {
            self.next = SCAN.end;
        }
    }

    /// Whether the line comes next. `complete` is after all paths.
    pub fn accepts(&mut self, line: &str, complete: bool) -> bool {
        self.skip();
        let Some((text, place)) = SCRIPT.get(self.next) else { return false };
        self.next += 1;
        *text == line
            && match *place {
                Place::After(kind, i) => self.after == Some((kind, i)) && !self.departed,
                Place::Body => complete,
                Place::Departure => complete && self.departed != self.stays,
            }
    }

    pub fn is_complete(&mut self) -> bool {
        self.skip();
        self.next == SCRIPT.len()
    }
}
