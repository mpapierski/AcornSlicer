//! Where the settings of a stage are from.
use super::Selection;
use super::cards::setting_name;
use super::outputs::producer;
use crate::options::{OptionEditor, OptionKey, PrintOptions, has_own};
use crate::switches;
use slicer::procedures::FirmwarePolicy;
use slicer::{Branch, LayerId, Node, Report, Switch};

/// Where the value of a setting without a number is from.
fn switch_source<'a>(switch: Switch, b: &Branch, job: &'a profiles::Job) -> &'a str {
    use Switch::*;
    if switches::object_has(switch, &b.overrides) {
        return "Object override";
    }
    if switches::job_has(switch, &job.overrides) {
        return "Job override";
    }
    match switch {
        VerticalShells | FloatingShells | NarrowFill | PrintSequence | ArcFitting | LoopDirection | SmoothSpeeds => {
            &job.process.name
        }
        LayerRetraction | LiftStrategy | Wipe => "Tool and filament",
        InfillRetraction => "Process and filament",
        FirstLayerScan => &job.printer.name,
        OverhangFan | FullFanLayer | SlowLayerFan => &job.materials[job.active_tool].name,
    }
}

/// Whether any edited setting can change what a stage says. It does not name them one by one.
pub(super) fn compares_all(stage: &Node) -> bool {
    stage.name == "X1C profile"
}

/// Read the settings bound to the displayed report. A newly selected
/// profile may still be evaluating while that report remains on screen.
pub(super) fn setting_sources(
    key: Selection,
    b: &Branch,
    layer: LayerId,
    job: &profiles::Job,
    profile: &profiles::Resolved,
    report: &Report,
) -> Vec<String> {
    let options = report.options(b);
    let mut lines = Vec::new();
    match key {
        Selection::Other => return lines,
        Selection::Gcode => {
            let firmware = &options.planning.job.firmware;
            let source = if job.overrides.dialect.is_some() { "Job override" } else { &job.printer.name };
            let mm = |um: i64| um as f64 / 1000.;
            let ([x, y], [u, v]) = (firmware.origin_um.map(mm), firmware.tool_offset_um.map(mm));
            lines.extend([
                format!("Dialect {:?} · {source}", firmware.dialect),
                format!("Machine origin {x:.2}, {y:.2} mm · {}", job.printer.name),
                format!("Tool offset {u:.3}, {v:.3} mm · {}", job.printer.name),
            ]);
        }
        Selection::HookSchedule => {
            let pictures = profile.procedures.policy == FirmwarePolicy::X1Carbon { time_lapse: true };
            let source = if job.overrides.time_lapse.is_some() { "Job override" } else { "Slicer default" };
            lines.push(format!("Time-lapse {} · {source}", if pictures { "on" } else { "off" }));
        }
        Selection::PrinterCommands => {
            let scan = Switch::FirstLayerScan;
            let value = scan.value(&options.planning);
            lines.push(format!("{} {value} · {}", scan.label(), switch_source(scan, b, job)));
        }
        Selection::Validation => {
            lines.push(format!("{} · Tool {}", job.printer.name, job.active_tool + 1));
            lines.extend(profile.warnings.iter().cloned());
        }
        _ => {}
    }
    // A stage names all that it reads. That of an area only draws what the one before it gave.
    let mut stage = producer(report, key.port(report, b));
    if matches!(key, Selection::Geometry(f) if f.is_area())
        && let Some(before) = stage.inputs.first()
    {
        stage = producer(report, before);
    }
    if compares_all(stage) {
        lines.push("It compares all settings with those of the presets.".into());
    }
    let inputs = report.setting_inputs(stage, layer);
    lines.extend(inputs.switches.iter().map(|&switch| {
        let source = switch_source(switch, b, job);
        format!("{} {} · {source}", switch.label(), switch.value(&options.planning))
    }));
    lines.extend(inputs.numeric.iter().map(|&key| {
        let local = has_own(&b.overrides, key);
        let source = if local { "Object override" } else { &profile.origins[&key] };
        format!("{} {} · {source}", setting_name(key), value(key, &options))
    }));
    lines
}

/// The value of a setting, and what zero means, which its label tells in the panel.
fn value(key: OptionKey, o: &PrintOptions) -> String {
    let text = key.format(o);
    match key.spec().label.split_once(" (0 = ") {
        Some((_, zero)) if key.get(o) == 0. => format!("{text} ({zero}"),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_is_told_with_its_meaning() {
        let mut o = PrintOptions::default();
        for (key, number, text) in [
            (OptionKey::OverhangQuarter, 0., "0 mm/s (normal)"),
            (OptionKey::OverhangQuarter, 40., "40 mm/s"),
            (OptionKey::ElephantFoot, 0., "0.000 mm (off)"),
            (OptionKey::HopAbove, 0., "0.000 mm"),
            (OptionKey::ThinWalls, 0., "Off"),
        ] {
            key.set(&mut o, number);
            assert_eq!(value(key, &o), text, "{key:?}");
        }
    }
}
