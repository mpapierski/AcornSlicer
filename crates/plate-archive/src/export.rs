//! An opt-in local file for the single reviewed X1C configuration. All
//! executable bytes come from the replayed listing, including the vendor
//! procedures. Inspection archives and generic jobs cannot be converted.
use crate::{Prepared, prepare, publish};
use mesh::Plate;
use pipeline::{Artifact, Result, Stage, StageStats};
use profiles::{Job, PrintOptions, Registry};
use slicer::{
    Gcode, Slicer,
    replay::{Instruction, language},
};
use std::{path::Path, sync::atomic::AtomicBool};

/// Only the typed export path can create a file. Keep the payload immutable
/// and separate from any editable UI report or source model.
pub struct LocalGcode {
    data: Artifact<String>,
    source: pipeline::Fingerprint,
    pub layers: usize,
    pub deposits: usize,
    pub opaque_commands: usize,
    pub procedures: StageStats,
    pub formatting: StageStats,
}
impl LocalGcode {
    pub fn matches_preview(&self, preview: &slicer::Report) -> bool {
        self.source == preview.gcode.fingerprint()
    }
    pub fn byte_len(&self) -> usize {
        self.data.len()
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        if !path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
            s.ends_with(".gcode")
                && !s.ends_with(".preview.gcode")
                && s.len() > ".gcode".len()
                && !s.chars().any(char::is_control)
        }) {
            return Err("Choose a new .gcode file outside the preview namespace".into());
        }
        publish(path, self.data.as_bytes())
    }
}

// A preset name alone doesn't constrain a locally edited vendor bundle.
// In addition to the shared thermal, material and motion checks, bind
// export to the geometry, cooling and speed policies tested together.
fn profile(o: &PrintOptions) -> Result<()> {
    let p = o.planning;
    let s = o.strength;
    let w = p.widths;
    if s.walls != 2
        || s.top_layers != 5
        || s.bottom_layers != 3
        || s.density.percent() != 15
        || w.first_um != Some(500)
        || [w.outer_um, w.inner_um, w.solid_um, w.sparse_um] != [420, 450, 420, 450]
        || p.bead_shape != slicer::BeadShape::Rounded
        || p.infill_overlap_percent != 15
        || p.elephant_foot_um != 150
        || p.wall_resolution.max_deviation_um != 12
        || p.plane_side != mesh::PlaneSide::Solid
        || p.sequence != slicer::Sequence::ByLayer
        || p.bridges.nozzle_um != 400
        || p.bridges.flow_permille != 1000
        || p.bridges.angle_degrees != 0
        || p.bridges.thick_external
    {
        return Err("X1C file export requires Standard geometry, two walls, five top and three bottom layers, and 15% infill".into());
    }
    let f = p.job.fan;
    let slow = p.job.slowdown;
    if [f.first_layers, f.first_percent, f.min_percent, f.max_percent] != [1, 0, 100, 100]
        || p.job.auxiliary_fan
            != Some(slicer::AuxiliaryFanSettings {
                off_layers: 1,
                percent: 70,
            })
        || slow.at_floor != slicer::CoolingAtFloor::Continue
        || slow.min_layer_ms != 4000
        || slow.min_print_mm_s != 20
    {
        return Err("X1C file export requires the reviewed PLA Basic cooling profile".into());
    }
    let v = p.machine.speed;
    let a = p.acceleration;
    if [
        v.wall_mm_s,
        v.infill_mm_s,
        v.skin_mm_s,
        v.travel_mm_s,
        v.max_flow_hundredths,
    ] != [200, 270, 250, 500, 2100]
        || [v.inner_wall_mm_s, v.first_layer_mm_s, v.first_fill_mm_s] != [Some(300), Some(50), Some(105)]
        || [
            a.default,
            a.first,
            a.outer,
            a.inner,
            a.top,
            a.sparse,
            a.travel,
            a.first_travel,
            a.short_travel,
        ] != [10000, 500, 5000, 0, 2000, 10000, 10000, 6000, 250]
        || p.job.approach.lift_um != 200
    {
        return Err("X1C file export requires Standard speeds, acceleration and approach".into());
    }
    Ok(())
}

pub fn export_x1c(
    slicer: &Slicer,
    registry: &Registry,
    job: &Job,
    plate: &Plate,
    cancel: &AtomicBool,
) -> Result<LocalGcode> {
    let resolved = registry.resolve(job)?;
    if job.printer.name.as_ref() != "Bambu Lab X1 Carbon 0.4 nozzle"
        || job.process.name.as_ref() != "0.20mm Standard @BBL X1C"
        || job.materials.len() != 1
        || job.materials[0].name.as_ref() != "Bambu PLA Basic @BBL X1C"
    {
        return Err("Select X1 Carbon 0.4 mm, 0.20 mm Standard and Bambu PLA Basic for the X1C".into());
    }
    profile(&resolved.options)?;
    let Prepared {
        report,
        reviewed,
        review,
        ..
    } = prepare(slicer, registry, job, &resolved, plate, cancel)?;
    let layers = report.layer_times.len();
    let support = report.plan.branches[0]
        .support
        .as_ref()
        .ok_or("Missing support checks")?;
    for i in 0..layers {
        let layer = report
            .run
            .layer_output(&support.islands, slicer::LayerId(i))
            .ok_or("Missing contact audit")?;
        // Round the measured comparison envelope up to whole millimetres.
        // These are software coverage limits, not material ratings.
        for (role, length, limit) in [("wall", layer.free_wall_um, 19), ("fill", layer.free_line_um, 14)] {
            if length > limit * 1000 {
                return Err(format!(
                    "Unsupported {role} run of {:.3} mm on layer {} exceeds the reviewed {limit} mm span",
                    length as f64 / 1000.,
                    i + 1
                ));
            }
        }
    }
    let tags = report.x1c_viewer_tags().ok_or("Missing X1C layer metadata")?;
    if tags.max_z_um != 200 * layers as i64 || report.layer_times.iter().any(|l| l.duration_ms == 0) {
        return Err("X1C export requires complete 0.20 mm layers".into());
    }
    let opaque_commands = report.checks().ok_or("Missing X1C replay")?.unknowns();
    let deposits = report.flow_audit().ok_or("Missing X1C flow checks")?.deposits;
    let file = reviewed.then(Format { opaque_commands });
    let run = slicer.engine.evaluate(&file, cancel)?;
    Ok(LocalGcode {
        layers,
        deposits,
        opaque_commands,
        procedures: run.stats(&review.node),
        formatting: run.stats(&file.node),
        data: run.value,
        source: report.gcode.fingerprint(),
    })
}

#[derive(Hash)]
struct Format {
    opaque_commands: usize,
}
impl Stage for Format {
    type Input = Gcode;
    type Output = String;
    const NAME: &'static str = "X1C file";
    fn settings(&self) -> String {
        "Local G-code · single-filament PLA Basic · textured PEI".into()
    }
    fn run(&self, code: &Gcode) -> Result<String> {
        let mut opaque = 0;
        for i in 0..code.line_count() {
            let line = code.line(i).ok_or("Missing G-code line")?;
            if !line.bytes().all(|b| b == b'\t' || (32..127).contains(&b)) {
                return Err(format!("Unsupported X1C file character on line {}", i + 1));
            }
            let vendor = code.procedure_for_line(i).is_some();
            match language::parse(line) {
                Instruction::Unknown(_) if vendor => opaque += 1,
                Instruction::Unknown(_) | Instruction::Invalid(_) => {
                    return Err(format!("Unreviewed instruction on line {}", i + 1));
                }
                _ => {}
            }
        }
        if opaque != self.opaque_commands {
            return Err("Unresolved replay effects outside the reviewed X1C procedures".into());
        }
        wrap(code.as_str())
    }
    fn bytes(out: &String) -> usize {
        out.capacity()
    }
}

const HEADER: &str = "; HEADER_BLOCK_START
; Generated by experimental_slicer
; Experimental X1 Carbon 0.4 mm - offline checks only, no physical verification
; Bambu PLA Basic, textured PEI, single filament
; filament_density: 1.26
; filament_diameter: 1.75
; filament: 1
";
const CONFIG: &str = "; HEADER_BLOCK_END

; CONFIG_BLOCK_START
; printer_model = Bambu Lab X1 Carbon
; printer_settings_id = Bambu Lab X1 Carbon 0.4 nozzle
; nozzle_diameter = 0.4
; curr_bed_type = Textured PEI Plate
; filament_type = PLA
; filament_diameter = 1.75
; filament_density = 1.26
; filament_settings_id = \"Bambu PLA Basic @BBL X1C\"
; print_settings_id = 0.20mm Standard @BBL X1C
; layer_height = 0.2
; wall_loops = 2
; sparse_infill_pattern = rectilinear
; sparse_infill_density = 15%
; top_shell_layers = 5
; bottom_shell_layers = 3
; use_relative_e_distances = 1
; CONFIG_BLOCK_END

; EXECUTABLE_BLOCK_START
";
const END: &str = "; EXECUTABLE_BLOCK_END\n";

// Replace only the reader preamble. Never rewrite a command, coordinate,
// inline comment or vendor block. Keep source names out of machine code.
fn wrap(checked: &str) -> Result<String> {
    let (comments, commands) = checked
        .split_once("\nM201 ")
        .ok_or("Missing X1C controller setup")?;
    let layers = comments.strip_prefix("; Inspection only - X1 Carbon vendor preview, do not print\n; Generated by experimental_slicer\n")
        .ok_or("Unexpected X1C preview header")?;
    if layers.lines().count() != 2
        || !layers.starts_with("; total layer number: ")
        || !layers.contains("\n; max_z_height: ")
        || !commands.ends_with('\n')
        || commands.contains("_BLOCK_START")
        || commands.contains("_BLOCK_END")
    {
        return Err("Unexpected X1C reader metadata".into());
    }
    let body = &checked[comments.len() + 1..];
    let result = format!("{HEADER}{layers}\n{CONFIG}{body}{END}");
    let executable = |line: &&str| !line.trim().is_empty() && !line.trim_start().starts_with(';');
    if !result
        .lines()
        .filter(executable)
        .eq(checked.lines().filter(executable))
    {
        return Err("X1C executable changed during packaging".into());
    }
    Ok(result)
}
