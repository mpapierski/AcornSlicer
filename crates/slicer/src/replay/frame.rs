//! The lines around Studio's layers that belong to neither a procedure nor a path. They have
//! to be there, in this order and at these places.
use crate::gcode::{AUXILIARY_OFF, Firmware, exhaust_fan};
use crate::procedures::{HookKind, ScheduledCall};
use std::borrow::Cow;

#[derive(Clone, Copy)]
enum Place {
    After(HookKind, usize),
    /// After the last path. Layers can follow that print nothing.
    Body,
    /// After the nozzle has left the last path.
    Departure,
}

/// Which lines a listing of so many layers has, and of so many on the bed. All but a few are the
/// same in every print.
fn script(layers: usize, on_bed: usize, firmware: Firmware) -> Vec<(Cow<'static, str>, Place)> {
    use HookKind::*;
    use Place::*;
    let mut script = vec![
        ("; MACHINE_START_GCODE_END".into(), After(MachineStart, 0)),
        (";VT0 H-1".into(), After(FilamentStart, 0)),
    ];
    if let Some(percent) = firmware.exhaust_percent {
        script.push((exhaust_fan(percent).into(), After(FilamentStart, 0)));
    }
    let mut add = |place, lines: &[&'static str]| {
        script.extend(lines.iter().map(|&line| (Cow::from(line), place)));
    };
    add(
        After(FilamentStart, 0),
        &[
            "G90",
            "G21",
            "M83 ; use relative distances for extrusion",
            "M981 S1 P20000 ;open spaghetti detector",
        ],
    );
    if layers > on_bed {
        // The first one above the bed.
        let second = After(LayerChange, on_bed);
        add(second, &["; open powerlost recovery", "M1003 S1"]);
        if firmware.scan_first_layer {
            add(second, &["M976 S1 P1 ; scan model before printing 2nd layer", "M400 P100"]);
        }
        add(Body, &["; close powerlost recovery", "M1003 S0"]);
    }
    add(Departure, &["M106 S0"]);
    if firmware.auxiliary_fan_p2 {
        add(Departure, &[AUXILIARY_OFF]);
    }
    add(
        Departure,
        &[
            "M981 S0 P20000 ; close spaghetti detector",
            "; FEATURE: Custom",
            "; MACHINE_END_GCODE_START",
        ],
    );
    script
}

pub(super) struct Lines {
    script: std::vec::IntoIter<(Cow<'static, str>, Place)>,
    after: Option<(HookKind, usize)>,
    departed: bool,
    /// Nothing moves after the last path.
    stays: bool,
}

impl Lines {
    pub fn new(layers: usize, on_bed: usize, stays: bool, firmware: Firmware) -> Self {
        let script = script(layers, on_bed, firmware).into_iter();
        Self { script, after: None, departed: false, stays }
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

    /// Whether the line comes next. `complete` is after all paths.
    pub fn accepts(&mut self, line: &str, complete: bool) -> bool {
        let Some((text, place)) = self.script.next() else { return false };
        text == line
            && match place {
                Place::After(kind, i) => self.after == Some((kind, i)) && !self.departed,
                Place::Body => complete,
                Place::Departure => complete && self.departed != self.stays,
            }
    }

    pub fn is_complete(&self) -> bool {
        self.script.len() == 0
    }
}
