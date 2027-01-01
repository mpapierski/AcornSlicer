//! Where the settings of a stage are from.
use super::Selection;
use super::outputs::producer;
use crate::options::{OptionEditor, has_own};
use crate::switches;
use slicer::{Branch, LayerId, Report, Switch};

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
        Selection::Validation => {
            lines.push(format!("{} · Tool {}", job.printer.name, job.active_tool + 1));
            lines.extend(profile.warnings.iter().cloned());
        }
        _ => {}
    }
    // A stage names all that it reads.
    let inputs = report.setting_inputs(producer(report, key.port(report, b)), layer);
    lines.extend(inputs.switches.iter().map(|&switch| {
        let source = switch_source(switch, b, job);
        format!("{} {} · {source}", switch.label(), switch.value(&options.planning))
    }));
    lines.extend(inputs.numeric.iter().map(|&key| {
        let local = has_own(&b.overrides, key);
        let source = if local { "Object override" } else { &profile.origins[&key] };
        format!("{} {} · {source}", key.spec().label, key.format(&options))
    }));
    lines
}
