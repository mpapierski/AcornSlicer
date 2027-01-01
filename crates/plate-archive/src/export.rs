//! An opt-in local file for the single reviewed X1C configuration. All
//! executable bytes come from the replayed listing, including the vendor
//! procedures. Inspection archives and generic jobs cannot be converted.
use crate::{
    check_envelope, check_profile, manifest, open_bridges, procedures, publish, single_placement, sparse_infill,
};
use mesh::Plate;
use pipeline::{Artifact, Port, Result, Stage, StageStats};
use profiles::{Job, PrintOptions, Registry, Resolved};
use slicer::{
    ExportPlan, Frame, Gcode, IslandAudit, LayerStack, LayerTime, OwnSpeed, Plan, Planning, PlateLayout,
    PrintPlan, Report, Slicer, Speed, Strength, ViewerTags,
    replay::{Instruction, Parsed},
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
    /// What to look at before the print.
    pub warning: Option<String>,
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
fn profile(p: Planning, s: Strength) -> Result<()> {
    let w = p.widths;
    if s.walls != 2
        || s.top_layers != 5
        || s.bottom_layers != 3
        || s.density.percent() != 15.
        || w.first_um != Some(500)
        || w.first_fill_um != Some(500)
        || [w.outer_um, w.inner_um, w.solid_um, w.top_um, w.sparse_um] != [420, 450, 420, 420, 450]
        || p.infill_overlap_percent != 15
        || p.elephant_foot_um != 150
        || p.wall_resolution.max_deviation_um != 12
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
        || (f.keeps_running, f.full_layer) != (true, 0)
        || p.job.auxiliary_fan
            != Some(slicer::AuxiliaryFanSettings {
                off_layers: 1,
                percent: 70,
                first_percent: 0,
                full_layer: 0,
            })
        || !slow.enabled
        || slow.min_layer_ms != 4000
        || slow.min_print_mm_s != Some(Speed::new(20))
    {
        return Err("X1C file export requires the reviewed PLA Basic cooling profile".into());
    }
    let v = p.machine.speed;
    let a = p.acceleration;
    if [
        v.wall_mm_s,
        v.infill_mm_s,
        v.gap_mm_s,
        v.skin_mm_s,
        v.travel_mm_s,
    ] != [200, 270, 250, 250, 500].map(Speed::new)
        || v.vertical_shell.resolve(v.skin_mm_s) != 200.
        || (v.small_loop.resolve(v.wall_mm_s), v.small_loop_um) != (100., 0)
        || v.max_flow_milli != 21_000
        || [v.inner_wall_mm_s, v.top_mm_s] != [300, 200].map(|n| OwnSpeed::At(Speed::new(n)))
        || [v.first_layer_mm_s, v.first_fill_mm_s] != [50, 105].map(|n| Some(Speed::new(n)))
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
    {
        return Err("X1C file export requires Standard speeds and acceleration".into());
    }
    Ok(())
}

/// A single immutable evaluation for the viewer and the local writer.
/// A blocked export leaves the full report available for diagnosis.
pub struct Preview {
    pub report: Report,
    pub file: Result<LocalGcode>,
}

pub fn export_x1c(
    slicer: &Slicer,
    registry: &Registry,
    job: &Job,
    plate: &Plate,
    cancel: &AtomicBool,
) -> Result<LocalGcode> {
    slice_preview(slicer, registry, job, plate, None, &Default::default(), cancel)?.file
}

/// Resolve the trusted profile here. The caller may preview arbitrary edits,
/// but only a plan matching the reviewed resolved settings can yield a file.
pub fn slice_preview(
    slicer: &Slicer,
    registry: &Registry,
    job: &Job,
    plate: &Plate,
    edited: Option<PrintOptions>,
    overrides: &std::collections::HashMap<mesh::ObjectId, slicer::Overrides>,
    cancel: &AtomicBool,
) -> Result<Preview> {
    let resolved = registry.resolve(job)?;
    let o = edited.unwrap_or(resolved.options);
    let mut plan = slicer
        .plan_in_area(
            plate,
            o.slice,
            o.strength,
            overrides,
            o.planning,
            resolved.area.clone(),
        )
        .with_procedures(resolved.procedures.clone())
        .with_replay();
    let review = procedures::review(&plan);
    if let Some(port) = review.as_ref() {
        plan.export = attach(&plan, registry, job, &resolved, plate, o, port);
    }
    let report = slicer.slice(plan, cancel)?;
    let file = local_file(&report, review.as_ref());
    Ok(Preview { report, file })
}

// Only callable on the fresh evaluation above. Never mint an export from
// user-supplied bytes or a public, potentially edited Report.
fn local_file(report: &Report, review: Option<&Port<Result<()>>>) -> Result<LocalGcode> {
    let graph = report
        .plan
        .export
        .as_ref()
        .ok_or("Requires a complete X1 Carbon preview and replay")?;
    let data = report
        .run
        .output(&graph.file)
        .ok_or("Missing checked X1C file")?
        .as_ref()
        .map_err(Clone::clone)?;
    let checked = report
        .run
        .output(&graph.checked)
        .ok_or("Missing export decision")?
        .as_ref()
        .map_err(Clone::clone)?;
    if checked.fingerprint() != report.gcode.fingerprint() {
        return Err("The checked listing differs from the preview.".into());
    }
    Ok(LocalGcode {
        data: data.clone(),
        warning: open_bridges(report),
        source: checked.fingerprint(),
        layers: report.layer_times.len(),
        deposits: report.flow_audit().ok_or("Missing X1C flow checks")?.deposits,
        opaque_commands: report.checks().ok_or("Missing X1C replay")?.unknowns(),
        procedures: report.run.stats(&review.ok_or("Missing procedure gate")?.node),
        formatting: report.run.stats(&graph.file.node),
    })
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);
type Decision = Result<()>;
fn decision_bytes(out: &Decision) -> usize {
    out.as_ref().err().map_or(0, String::capacity)
}

// Bind registry identities and vendor metadata once, outside the geometry
// cache. Numeric release constraints belong only to the export leaf.
fn bind(registry: &Registry, job: &Job, r: &Resolved, plate: &Plate) -> Result<()> {
    if job.printer.name.as_ref() != "Bambu Lab X1 Carbon 0.4 nozzle"
        || job.process.name.as_ref() != "0.20mm Standard @BBL X1C"
        || job.materials.len() != 1
        || job.materials[0].name.as_ref() != "Bambu PLA Basic @BBL X1C"
    {
        return Err("Select X1 Carbon 0.4 mm, 0.20 mm Standard and Bambu PLA Basic for the X1C".into());
    }
    check_profile(registry, job, r)?;
    if plate.bed_size != r.options.bed_size {
        return Err("Plate size differs from the selected printer".into());
    }
    Ok(())
}

#[derive(Hash)]
struct Policy {
    same_settings: bool,
    planning: Planning,
    strength: Strength,
}
impl Stage for Policy {
    type Input = Pair<Decision, Result<mesh::ObjectId>>;
    type Output = Decision;
    const NAME: &'static str = "X1C profile";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Single object · Standard 0.20 mm · PLA Basic · textured PEI".into()
    }
    fn run(&self, (selected, placed): &Self::Input) -> Result<Decision> {
        if !self.same_settings {
            return Ok(Err("Export requires the profile’s path settings and global strength.".into()));
        }
        let allowed = (**selected).clone().and(placed.as_ref().map(|_| ()).map_err(Clone::clone));
        Ok(allowed.and_then(|()| profile(self.planning, self.strength)))
    }
    fn bytes(out: &Decision) -> usize {
        decision_bytes(out)
    }
}

#[derive(Hash)]
struct Envelope {
    offset: [i64; 2],
    bed: [u32; 2],
}
impl Stage for Envelope {
    type Input = Pair<Pair<PrintPlan, Gcode>, Pair<PlateLayout, Result<mesh::ObjectId>>>;
    type Output = Decision;
    const NAME: &'static str = "Bed check";
    fn settings(&self) -> String {
        "Carriage limits, purge strip, cutter exclusion and bed contact".into()
    }
    fn run(&self, (print, plate): &Self::Input) -> Result<Decision> {
        Ok(plate.1.as_ref().map_err(Clone::clone).and_then(|&id| {
            check_envelope(&print.0, &print.1, self.offset)?;
            manifest::check_contact(&plate.0, id, self.bed)?;
            Ok(())
        }))
    }
    fn bytes(out: &Decision) -> usize {
        decision_bytes(out)
    }
}

#[derive(Hash)]
struct Coverage {
    wall_um: u64,
    fill_um: u64,
}
type Spans = Vec<Artifact<LayerStack<IslandAudit>>>;
impl Coverage {
    fn verify(&self, layers: &[LayerTime], top: i64, spans: &Spans) -> Decision {
        let [stack] = spans.as_slice() else {
            return Err("Expected one support audit".into());
        };
        // Studio closes gaps between slices, which can leave nothing of a tip, and counts a splinter
        // thinner than a micrometre as a layer. Such layers have nothing to print.
        let printed = stack.iter().rposition(|layer| layer.regions > 0).map_or(0, |top| top + 1);
        if printed != layers.len() || layers.iter().enumerate().any(|(i, l)| l.run.layer.0 != i) {
            return Err("One or more model layers have no paths".into());
        }
        if top != 200 * layers.len() as i64 || layers.iter().any(|l| l.duration_ms == 0) {
            return Err("X1C export requires complete 0.20 mm layers".into());
        }
        for (i, layer) in stack.iter().enumerate() {
            for (role, length, limit) in [
                ("wall", layer.free_wall_um, self.wall_um),
                ("fill", layer.free_line_um, self.fill_um),
            ] {
                if length > limit {
                    return Err(format!(
                        "Unsupported {role} run of {:.3} mm on layer {} exceeds the reviewed {} mm span",
                        length as f64 / 1000.,
                        i + 1,
                        limit / 1000
                    ));
                }
            }
        }
        Ok(())
    }
}
impl Stage for Coverage {
    type Input = Pair<Pair<Vec<LayerTime>, ViewerTags>, Spans>;
    type Output = Decision;
    const NAME: &'static str = "Coverage";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "Reviewed spans · walls {} mm · fill {} mm",
            self.wall_um / 1000,
            self.fill_um / 1000
        )
    }
    fn run(&self, (timing, spans): &Self::Input) -> Result<Decision> {
        Ok(self.verify(&timing.0, timing.1.max_z_um, spans))
    }
    fn bytes(out: &Decision) -> usize {
        decision_bytes(out)
    }
}

#[derive(Hash)]
struct Instructions;
impl Instructions {
    fn verify(code: &Gcode, blocks: &[Artifact<Parsed>], expected: usize) -> Decision {
        let mut opaque = 0;
        let mut count = 0;
        for (i, instruction) in blocks.iter().flat_map(|b| &b.instructions).enumerate() {
            count += 1;
            let line = code.line(i).ok_or("Missing G-code line")?;
            if !line.bytes().all(|b| b == b'\t' || (32..127).contains(&b)) {
                return Err(format!("Unsupported X1C file character on line {}", i + 1));
            }
            match instruction {
                Instruction::Progress
                    if code.progress_for_line(i).is_none() && code.procedure_for_line(i).is_none() =>
                {
                    return Err(format!("Unscheduled X1C progress on line {}", i + 1));
                }
                // Replay requires the exact text and place of the fixed lines.
                Instruction::Unknown(_)
                    if code.procedure_for_line(i).is_some()
                        || code.frame_for_line(i) == Some(Frame::Fixed) =>
                {
                    opaque += 1;
                }
                // Replay requires those of the plate, in the form that the listing has.
                Instruction::Objects(_) if code.frame_for_line(i) == Some(Frame::Label) => {}
                Instruction::Objects(_) | Instruction::Unknown(_) | Instruction::Invalid(_) => {
                    return Err(format!("Unreviewed instruction on line {}", i + 1));
                }
                _ => {}
            }
        }
        if count != code.line_count() || opaque != expected {
            return Err("Unresolved replay effects outside the reviewed X1C procedures".into());
        }
        Ok(())
    }
}
impl Stage for Instructions {
    type Input = Pair<Gcode, Pair<Vec<Artifact<Parsed>>, usize>>;
    type Output = Decision;
    const NAME: &'static str = "Instructions";
    fn settings(&self) -> String {
        "ASCII, complete parsing and reviewed vendor instructions".into()
    }
    fn run(&self, (code, replay): &Self::Input) -> Result<Decision> {
        Ok(Self::verify(code, &replay.0, *replay.1))
    }
    fn bytes(out: &Decision) -> usize {
        decision_bytes(out)
    }
}

#[derive(Hash)]
struct Approve;
impl Stage for Approve {
    type Input = Pair<Gcode, Vec<Artifact<Decision>>>;
    type Output = Result<Artifact<Gcode>>;
    const NAME: &'static str = "Eligibility";
    fn settings(&self) -> String {
        "All export checks must pass for this exact listing".into()
    }
    fn run(&self, (code, decisions): &Self::Input) -> Result<Self::Output> {
        Ok(decisions
            .iter()
            .try_for_each(|d| (**d).clone())
            .map(|()| code.clone()))
    }
    fn bytes(out: &Self::Output) -> usize {
        out.as_ref().err().map_or(0, String::capacity)
    }
}

#[derive(Hash)]
struct Format {
    /// Pattern and direction in degrees.
    infill: (&'static str, u16),
}
impl Stage for Format {
    type Input = Result<Artifact<Gcode>>;
    type Output = Result<Artifact<String>>;
    const NAME: &'static str = "X1C file";
    fn settings(&self) -> String {
        let (pattern, degrees) = self.infill;
        format!("Wrap verified executable bytes in the local file header · {pattern} infill at {degrees}°")
    }
    fn run(&self, checked: &Self::Input) -> Result<Self::Output> {
        Ok(checked
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|code| wrap(code, self.infill))
            .map(Artifact::new))
    }
    fn bytes(out: &Self::Output) -> usize {
        match out {
            Ok(data) => data.capacity(),
            Err(msg) => msg.capacity(),
        }
    }
}

fn attach(
    plan: &Plan,
    registry: &Registry,
    job: &Job,
    resolved: &Resolved,
    plate: &Plate,
    options: PrintOptions,
    review: &Port<Decision>,
) -> Option<ExportPlan> {
    let c = plan.composition.as_ref()?;
    let replay = plan.replay.as_ref()?;
    let selected = bind(registry, job, resolved, plate);
    let selected = Port::source("Selected profiles", Artifact::new(selected));
    // Where the object is does not depend on the settings, and the check of the bed only needs that.
    let placed = match single_placement(plate) {
        Ok(object) => {
            let (id, expected) = (object.id, object.local_bounds);
            let branch = plan.branches.iter().find(|b| b.id == id)?;
            branch.cut.derive("Reviewed object", move |cut| {
                if cut.mesh.invalid_faces == 0 && cut.source_bounds() == expected {
                    Ok(id)
                } else {
                    Err("Invalid mesh or object not resting on the plate".into())
                }
            })
        }
        Err(msg) => Port::source("Reviewed object", Artifact::new(Err(msg))),
    };
    let policy = selected.zip(&placed).then(Policy {
        same_settings: options == resolved.options
            && plan.branches.iter().all(|b| {
                let mut effective = options.planning;
                b.overrides.apply_shells(&mut effective);
                b.strength == options.strength && effective == options.planning
            }),
        planning: options.planning,
        strength: options.strength,
    });
    let envelope = plan.print.zip(&plan.gcode).zip(&c.layout.zip(&placed)).then(Envelope {
        offset: options.planning.job.firmware.tool_offset_um,
        bed: registry.printers[&job.printer].data.machine.bed_um,
    });
    let support = Port::gather(plan.branches.iter().map(|b| b.support.islands.all()).collect());
    // Offline comparison bounds, not material ratings.
    let coverage = plan
        .layer_times
        .zip(c.viewer.as_ref()?)
        .zip(&support)
        .then(Coverage {
            wall_um: 19000,
            fill_um: 14000,
        });
    let opaque = replay
        .check
        .derive("Opaque instructions", |checks| checks.unknowns());
    let instructions = plan.gcode.zip(&replay.parse.zip(&opaque)).then(Instructions);
    let gates = vec![
        policy,
        plan.x1c_preview_gate()?,
        envelope,
        coverage,
        review.clone(),
        instructions,
    ];
    let checked = plan.gcode.zip(&Port::gather(gates.clone())).then(Approve);
    let file = checked.then(Format { infill: sparse_infill(options.strength) });
    Some(ExportPlan { gates, checked, file })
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
; wall_generator = classic
; gap_infill_speed = 250
; filter_out_gap_fill = 0
; detect_thin_wall = 0
; slice_closing_radius = 0.049
; top_one_wall_type = all top
; top_area_threshold = 200%
; top_surface_pattern = monotonicline
; bottom_surface_pattern = monotonic
; sub_top_surface_pattern = monotonic
; minimum_sparse_infill_area = 15
; only_one_wall_first_layer = 0
; sparse_infill_density = 15%
; top_shell_layers = 5
; bottom_shell_layers = 3
; use_relative_e_distances = 1
";
const BEGIN: &str = "; CONFIG_BLOCK_END

; EXECUTABLE_BLOCK_START
";
const END: &str = "; EXECUTABLE_BLOCK_END\n";

// Replace only the reader preamble. Never rewrite a command, coordinate,
// inline comment or vendor block. Keep source names out of machine code.
fn wrap(code: &Gcode, (pattern, degrees): (&str, u16)) -> Result<String> {
    let first = code.line_for_progress(0).ok_or("Missing initial X1C progress")?;
    let checked = code.as_str();
    let header_len = checked.split_inclusive('\n').take(first).map(str::len).sum();
    let (comments, body) = checked.split_at(header_len);
    let layers = comments.strip_prefix("; Inspection only - X1 Carbon vendor preview, do not print\n; Generated by experimental_slicer\n")
        .ok_or("Unexpected X1C preview header")?;
    if layers.lines().count() != 2
        || !layers.starts_with("; total layer number: ")
        || !layers.contains("\n; max_z_height: ")
        || !body.starts_with("M73 P0 R")
        || !code.line(first + 1).is_some_and(|line| line.starts_with("M201 "))
        || !body.ends_with("\nM73 P100 R0\n")
        || body.contains("_BLOCK_START")
        || body.contains("_BLOCK_END")
    {
        return Err("Unexpected X1C reader metadata".into());
    }
    let infill = format!("; sparse_infill_pattern = {pattern}\n; infill_direction = {degrees}\n");
    let result = format!("{HEADER}{layers}{CONFIG}{infill}{BEGIN}{body}{END}");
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

#[cfg(test)]
mod tests {
    use super::*;
    use slicer::{LayerId, LayerRun, LayerSchedule};

    #[test]
    fn a_file_needs_paths_on_every_layer() {
        let run = |i| LayerRun { layer: LayerId(i), object: None, moves: 0..1 };
        let verify = |printed: &[usize], regions: [usize; 3]| {
            let layers: Vec<_> = printed.iter().map(|&i| LayerTime { run: run(i), duration_ms: 1000 }).collect();
            let audits = regions.map(|regions| Artifact::new(IslandAudit { regions, ..Default::default() }));
            let heights = LayerSchedule::new(vec![200, 400, 600]).unwrap();
            let stack = LayerStack::new(heights, audits.into()).unwrap();
            let top = 200 * layers.len() as i64;
            Coverage { wall_um: 19_000, fill_um: 14_000 }.verify(&layers, top, &vec![Artifact::new(stack)])
        };
        let missing = Err("One or more model layers have no paths".to_owned());
        assert_eq!(verify(&[0, 1, 2], [1; 3]), Ok(()));
        assert_eq!(verify(&[0, 1], [1; 3]), missing);
        assert_eq!(verify(&[0, 2], [1; 3]), missing);
        assert_eq!(verify(&[1, 2], [1; 3]), missing);
        // Nothing of the object is left there.
        assert_eq!(verify(&[0, 1], [1, 1, 0]), Ok(()));
    }

    /// The replay says how many instructions it does not know, and all lines have to be read.
    #[test]
    fn a_file_needs_every_instruction_reviewed() {
        let mut plate = Plate::new([256.; 2]);
        plate.add("block", mesh::Mesh::cuboid([0.; 3], [10., 10., 1.])).unwrap();
        let slicer = Slicer::default();
        let (slice, own) = (Default::default(), Default::default());
        let plan = slicer.plan(&plate, slice, Default::default(), &own).with_replay();
        let report = slicer.slice(plan, &AtomicBool::new(false)).unwrap();
        let blocks = report.run.output(&report.plan.replay.as_ref().unwrap().parse).unwrap();
        let verify = |blocks: &[_], expected| Instructions::verify(&report.gcode, blocks, expected);
        let unresolved = Err("Unresolved replay effects outside the reviewed X1C procedures".to_owned());
        assert_eq!(verify(blocks, 0), Ok(()));
        assert_eq!(verify(blocks, 1), unresolved);
        assert_eq!(verify(&blocks[..blocks.len() - 1], 0), unresolved);
    }
}
