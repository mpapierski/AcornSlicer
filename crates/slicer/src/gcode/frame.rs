//! The printer's own lines around the layers, which belong to neither a procedure nor a path:
//! `GCode::_do_export()` and `process_layer()`. They do not depend on the order of the paths, so
//! both listings take them from here, and the replay demands them.
use super::{AUXILIARY_OFF, Frame, exhaust_fan};
use crate::LayerId;
use crate::procedures::HookKind;
use ::studio::motion::{Command, Mark};
use mesh::ObjectId;
use pipeline::{Result, Stage};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Place {
    /// Right after this procedure.
    After(HookKind, usize),
    /// After the paths of so many layers. The last ones can print nothing.
    Paths(usize),
    /// After the nozzle has left the last path.
    Departure,
}

/// A line that has to be in the listing, at this place and like this.
#[derive(Clone, Debug, Hash)]
pub struct PrinterLine {
    pub text: String,
    pub(crate) place: Place,
    pub(crate) frame: Frame,
}

/// `retract()` and `unretract()` around the scan, so that nothing drips onto the first layer.
#[derive(Clone, Copy, Hash)]
struct Pull {
    um: u32,
    mm_s: u32,
    back_mm_s: u32,
}

/// All but a few lines are the same in every print.
#[derive(Hash)]
pub(crate) struct PrinterCommands {
    scan: bool,
    /// Only for paths that do not pull the filament for the scan. Studio's do.
    pull: Option<Pull>,
    exhaust_percent: Option<u32>,
    auxiliary_fan: bool,
}

impl PrinterCommands {
    pub fn new(p: &crate::Planning, studio: bool) -> Self {
        let (retraction, scan) = (p.machine.retraction, p.scans_first_layer());
        let pull = Pull {
            um: retraction.distance_um,
            mm_s: retraction.speed_mm_s,
            back_mm_s: retraction.deretract_speed(),
        };
        Self {
            scan,
            pull: (scan && !studio && pull.um > 0).then_some(pull),
            exhaust_percent: p.job.firmware.exhaust_percent,
            auxiliary_fan: p.job.firmware.auxiliary_fan_p2,
        }
    }

    /// Which numbers of the settings it reads.
    pub fn keys(&self) -> &'static [crate::OptionKey] {
        use crate::OptionKey::{DeretractSpeed, RetractDistance, RetractSpeed};
        if self.pull.is_some() { &[RetractDistance, RetractSpeed, DeretractSpeed] } else { &[] }
    }
}

impl Stage for PrinterCommands {
    /// Which layer each run of the listing prints, and of which object if that is printed by
    /// itself.
    type Input = Vec<(Option<ObjectId>, LayerId)>;
    type Output = Vec<PrinterLine>;
    const NAME: &'static str = "Printer commands";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let exhaust = self.exhaust_percent.map_or("off".into(), |percent| format!("{percent}%"));
        let scan = if self.scan { "on" } else { "off" };
        format!("X1 Carbon · scan of the first layer {scan} · exhaust fan {exhaust}")
    }
    fn run(&self, layers: &Self::Input) -> Result<Self::Output> {
        use Frame::{Filament, Fixed};
        use HookKind::{FilamentStart, LayerChange, MachineStart};
        use Place::{After, Departure, Paths};
        let mut lines = Vec::new();
        if layers.is_empty() {
            return Ok(lines);
        }
        let mut add = |place, frame, text: &str| {
            lines.extend(text.lines().map(|text| PrinterLine { text: text.into(), place, frame }));
        };
        add(After(MachineStart, 0), Fixed, "; MACHINE_START_GCODE_END");
        let start = After(FilamentStart, 0);
        add(start, Fixed, ";VT0 H-1");
        if let Some(percent) = self.exhaust_percent {
            add(start, Fixed, &exhaust_fan(percent));
        }
        // `preamble()`
        add(start, Fixed, "G90\nG21\nM83 ; use relative distances for extrusion");
        add(start, Fixed, "M981 S1 P20000 ;open spaghetti detector");
        let mut from = 0;
        for object in layers.chunk_by(|below, above| below.0 == above.0) {
            let end = from + object.len();
            let second = from + object.partition_point(|(_, layer)| layer.0 == 0);
            from = end;
            if second == end {
                continue;
            }
            let second = After(LayerChange, second);
            add(second, Fixed, &Command::Mark(Mark::Recovery).to_string());
            if self.scan {
                if let Some(Pull { um, mm_s, .. }) = self.pull {
                    add(second, Filament, &format!("G1 E-{:.3} F{}", f64::from(um) / 1000., 60 * mm_s));
                }
                add(second, Fixed, &Command::Mark(Mark::Scan).to_string());
                if let Some(Pull { um, back_mm_s, .. }) = self.pull {
                    add(second, Filament, &format!("G1 E{:.3} F{}", f64::from(um) / 1000., 60 * back_mm_s));
                }
            }
            add(Paths(end), Fixed, "; close powerlost recovery\nM1003 S0");
        }
        add(Departure, Fixed, "M106 S0");
        if self.auxiliary_fan {
            add(Departure, Fixed, AUXILIARY_OFF);
        }
        add(Departure, Fixed, "M981 S0 P20000 ; close spaghetti detector");
        add(Departure, Fixed, "; FEATURE: Custom\n; MACHINE_END_GCODE_START");
        Ok(lines)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<PrinterLine>() + out.iter().map(|line| line.text.capacity()).sum::<usize>()
    }
}
