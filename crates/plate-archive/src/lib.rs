//! Local X1C exports and offline plate inspection. Both start from a
//! typed job and a plate. Neither accepts arbitrary G-code.
mod export;
pub use export::{LocalGcode, Preview, export_x1c, slice_preview};
mod manifest;
mod procedures;
mod thumbnail;

use manifest::{CHECKSUM, GCODE, Parts};
use md5::{Digest, Md5};
use mesh::{Plate, PlateObject};
use pipeline::{Artifact, Port, Result, Stage, StageStats};
use profiles::{BedSurface, Job, Metadata, Registry, Resolved};
use slicer::{Gcode, Report, Slicer, SparsePattern, Speed, WarningKind, procedures::FirmwarePolicy};
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use thumbnail::{Images, Render, Shape};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Appearance {
    /// RGB display colour, independent of material and motion.
    pub color: [u8; 3],
}
impl Default for Appearance {
    fn default() -> Self {
        Self { color: [0, 174, 66] }
    }
}

pub struct InspectionPlate {
    data: Artifact<Vec<u8>>,
    pub report: Report,
    /// What a print of this plate would have to look at.
    pub warning: Option<String>,
    pub thumbnails: StageStats,
    pub procedures: StageStats,
    pub packing: StageStats,
}
impl InspectionPlate {
    pub fn byte_len(&self) -> usize {
        self.data.len()
    }

    /// Publish once, after verifying the bytes read back from disk.
    pub fn save_preview(&self, path: &Path) -> Result<()> {
        check_preview_path(path)?;
        publish(path, &self.data, false)
    }
}

/// Whether a plate to look at can go to a new file of this name.
pub fn check_preview_path(path: &Path) -> Result<()> {
    let name = path.file_name().and_then(|v| v.to_str());
    if !name.is_some_and(|s| s.ends_with(".preview.gcode.3mf") && s.len() > ".preview.gcode.3mf".len()) {
        return Err(format!("{} · Use a new name ending in .preview.gcode.3mf", path.display()));
    }
    check_free(path)
}

/// Whether G-code can go to a new file of this name.
pub fn check_gcode_path(path: &Path) -> Result<()> {
    check_gcode_name(path)?;
    check_free(path)
}

fn check_gcode_name(path: &Path) -> Result<()> {
    let name = path.file_name().and_then(|s| s.to_str());
    if !name.is_some_and(|s| {
        s.ends_with(".gcode")
            && !s.ends_with(".preview.gcode")
            && s.len() > ".gcode".len()
            && !s.chars().any(char::is_control)
    }) {
        return Err(format!("{} · Use a name ending in .gcode, but not in .preview.gcode", path.display()));
    }
    Ok(())
}

fn check_free(path: &Path) -> Result<()> {
    let dir = folder(path);
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    // Also what a link points to.
    if path.symlink_metadata().is_ok() {
        return Err(taken(path));
    }
    Ok(())
}

fn taken(path: &Path) -> String {
    format!("{} exists already. Choose a new name", path.display())
}

fn folder(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// The file is either there as a whole or not at all, also in place of one that was there.
fn publish(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let of_file = |e: std::io::Error| format!("{} · {e}", path.display());
    let mut pending = tempfile::NamedTempFile::new_in(folder(path)).map_err(of_file)?;
    pending.write_all(bytes).map_err(of_file)?;
    pending.as_file().sync_all().map_err(of_file)?;
    let mut source = std::fs::File::open(pending.path()).map_err(of_file)?;
    compare(&mut source, bytes)?;
    let done = if replace { pending.persist(path) } else { pending.persist_noclobber(path) };
    done.map(|_| ()).map_err(|e| match e.error.kind() {
        std::io::ErrorKind::AlreadyExists => taken(path),
        _ => of_file(e.error),
    })
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn check_profile(registry: &Registry, job: &Job, resolved: &Resolved) -> Result<()> {
    let printer = &registry.printers[&job.printer].data;
    let machine = &printer.machine;
    if !resolved.warnings.is_empty() {
        return Err(resolved.warnings.join(" · "));
    }
    if job.active_tool != 0
        || job.materials.len() != 1
        || printer.tools.len() != 1
        || !resolved.options.planning.job.firmware.heated_bed
        || !resolved.options.planning.job.firmware.part_fan
        || printer.tools[0].nozzle_um != 400
        || machine.model_id.as_deref() != Some("BL-P001")
        || machine.bed_um != [256000; 2]
        || machine.origin_um != [0, 0]
        || resolved.bed_surface != Some(BedSurface::TexturedPei)
        || resolved.procedures.policy != FirmwarePolicy::X1Carbon
    {
        return Err("Requires X1 Carbon 0.4 mm, textured PEI and one filament".into());
    }
    let material = &registry.materials[&job.materials[0]].data;
    let o = &resolved.options;
    let p = &o.planning;
    let thermal = p.job.thermal;
    if job.materials[0].family() != "Bambu PLA Basic"
        || material.kind != "PLA"
        || material.filament_id.as_deref() != Some("GFA00")
        || material.density_g_cm3.as_ref().map(|d| d.value) != Some(1.26)
        || material.vendor.as_deref() != Some("Bambu Lab")
        || p.machine.extrusion.multiplier_bp != 9800
        || p.machine.extrusion.filament_diameter_nm != 1_750_000
        || [thermal.first_bed_c, thermal.bed_c] != [55; 2]
        || [thermal.first_nozzle_c, thermal.nozzle_c] != [220; 2]
    {
        return Err("Requires Bambu PLA Basic with the X1C textured PEI thermal profile".into());
    }
    let axes = slicer::AxisLimits {
        velocity_mm_s: [500, 500, 20],
        acceleration_mm_s2: [20000, 20000, 500],
    };
    let controller = slicer::ControllerLimits {
        axes,
        e_velocity_mm_s: 30,
        e_acceleration_mm_s2: 5000,
        print_mm_s2: 20000,
        retract_mm_s2: 5000,
        jerk_hundredths: [900, 900, 300, 250],
    };
    if p.profile.axes != axes
        || p.profile.controller != Some(controller)
        || p.profile.build_height_um != 250_000
        || machine.printable != [[0, 0], [256000, 0], [256000, 256000], [0, 256000]]
        || machine.excluded != [[[0, 0], [18000, 0], [18000, 28000], [0, 28000]]]
        || printer.tools[0].offset_um != [0, 2000]
        || p.job.firmware.tool_offset_um != printer.tools[0].offset_um
        || p.machine.retraction.distance_um != 800
        || p.machine.retraction.speed_mm_s != 30
        || p.machine.retraction.deretract_speed() != 30
    {
        return Err("X1C bed, motion limits or retraction differ from the supported profile".into());
    }
    let mut inherited = resolved.inherited.planning;
    inherited.job.auxiliary_fan = p.job.auxiliary_fan;
    inherited.job.time_lapse = p.job.time_lapse;
    if p.job
        .auxiliary_fan
        .is_none_or(|fan| fan.percent > 100 || fan.off_layers == 0)
    {
        return Err("Requires X1C auxiliary cooling with the first layer off".into());
    }
    if p.job.firmware.exhaust_percent.is_some() {
        return Err("The reviewed X1C program does not filter the air".into());
    }
    if p.machine
        .speed
        .overhang_wall_mm_s
        .is_none_or(|v| !(Speed::new(1)..=Speed::new(10)).contains(&v))
    {
        return Err("X1C requires unsupported wall slowdown to at most 10 mm/s".into());
    }
    if p.machine.speed.overhang_bands_mm_s != [0, 50, 30, 10].map(Speed::new)
        || p.machine.speed.bridge_mm_s != Speed::new(50)
    {
        return Err("X1C requires the reviewed wall overhang and bridge speeds".into());
    }
    if p.widths.base_um != 420 {
        return Err("X1C Auto lift requires a 0.42 mm base line width".into());
    }
    if p.hop
        != (slicer::HopSettings {
            height_um: 400,
            strategy: slicer::HopStrategy::Auto,
            above_um: 0,
            below_um: Some(249_000),
        })
        || p.wipe
            != (slicer::WipeSettings {
                enabled: true,
                distance_um: 2000,
                before_percent: 0,
            })
    {
        return Err(
            "X1C requires 0.4 mm Auto lift through 249 mm and a 2 mm wipe with 0% pre-retract".into(),
        );
    }
    if !p.reduce_infill_retraction
        || !p.machine.retraction.on_layer_change
        || p.machine.retraction.min_travel_um != 1000
        || registry.processes[&job.process].data.infill_retraction != profiles::InfillRetraction::Auto
    {
        return Err(
            "Requires X1C automatic infill reduction and layer retraction at a 1 mm travel threshold"
                .into(),
        );
    }
    if p.classic != slicer::ClassicSettings::default() || p.machine.speed.gap_mm_s != Speed::new(250) {
        return Err("The X1C profile requires Classic walls with gap infill at 250 mm/s, overhang detection on, thin wall detection off and one wall on all tops at 200%".into());
    }
    if p.slice_closing_radius_um != 49 {
        return Err("The X1C profile requires a slice gap closing radius of 0.049 mm".into());
    }
    let surfaces = slicer::SurfaceSettings {
        minimum_sparse_area_milli_mm2: 15_000,
        top_pattern: slicer::TopPattern::MonotonicLines,
        monotonic_bottom: true,
        monotonic_sub_top: true,
    };
    if p.surfaces != surfaces {
        return Err("The X1C profile requires monotonic bottom and sub-top fill, monotonic top lines and a minimum sparse infill area of 15 mm²".into());
    }
    // The one of the preset, and the one of the fixtures.
    let infill = (o.strength.sparse_pattern, o.strength.infill_degrees);
    if ![(SparsePattern::Grid, 45), (SparsePattern::Rectilinear, 0)].contains(&infill) {
        return Err("The X1C profile requires a grid at 45°, or rectilinear infill along the axes".into());
    }
    if p.vertical_shell != slicer::VerticalShell::Enabled {
        return Err("The X1C profile requires vertical shell reinforcement".into());
    }
    if !p.detect_narrow_internal_solid_infill || !p.detect_floating_vertical_shell {
        return Err(
            "The X1C profile requires narrow solid infill and floating vertical shell detection"
                .into(),
        );
    }
    if job.process.family() != "0.20mm Standard"
        || o.slice.layer_height != 0.2
        || o.slice.first_layer_height != 0.2
        || p != &inherited
        || o.bed_size != resolved.inherited.bed_size
        || p.machine.speed.max_flow_milli > 21_000
        || o.strength.walls == 0
        || o.strength.top_layers == 0
        || o.strength.bottom_layers == 0
    {
        return Err("Requires the X1C 0.20 mm Standard preset with walls and closed skins. Only strength and auxiliary fan overrides are supported".into());
    }
    // The file would not have what these presets ask for, like supports.
    let presets = [
        &registry.printers[&job.printer].meta,
        &registry.processes[&job.process].meta,
        &registry.materials[&job.materials[0]].meta,
    ];
    let differences: Vec<_> = presets.into_iter().flat_map(Metadata::differences).collect();
    if !differences.is_empty() {
        return Err(format!("Studio prints other values of these presets than we do: {}", differences.join(" · ")));
    }
    Ok(())
}

/// How many moves of bridges start or end beyond their support, as in Studio's own files.
fn open_bridges(report: &Report) -> Option<String> {
    let warnings = report.machine.validation.warnings.iter();
    let bridges = warnings.filter(|warning| warning.kind == WarningKind::UnsupportedBridge);
    let moves = match bridges.map(|warning| warning.occurrences).sum() {
        0 => return None,
        1 => "1 bridge move has".to_owned(),
        n => format!("{n} bridge moves have"),
    };
    Some(format!("{moves} an end without support below"))
}

/// The sparse infill of the single object.
fn sparse_infill(strength: slicer::Strength) -> (&'static str, u16) {
    let pattern = match strength.sparse_pattern {
        SparsePattern::Grid => "grid",
        SparsePattern::Gyroid => "gyroid",
        SparsePattern::Rectilinear => "rectilinear",
    };
    (pattern, strength.infill_degrees)
}

fn single_object(plate: &Plate) -> Result<&PlateObject> {
    let object = single_placement(plate)?;
    if object.mesh.positions.iter().flatten().any(|p| !p.is_finite())
        || object.mesh.bounds() != Some(object.local_bounds)
    {
        return Err("Invalid mesh or object not resting on the plate".into());
    }
    Ok(object)
}

fn single_placement(plate: &Plate) -> Result<&PlateObject> {
    let mut objects = plate.objects().iter().filter(|o| o.visible);
    let object = objects.next().ok_or("Missing printable object")?;
    if objects.next().is_some() {
        return Err("Only a single visible object is supported".into());
    }
    if object.mesh.positions.is_empty()
        || !object.mesh.positions.len().is_multiple_of(3)
        || object.offset.iter().any(|p| !p.is_finite())
        || object.world_bounds().min[2].abs() > 0.0005
    {
        return Err("Invalid mesh or object not resting on the plate".into());
    }
    Ok(object)
}

/// Validation covers model coordinates. Also check the carriage coordinates
/// after compensation. The reviewed leveling and flow calibration branches
/// can deposit up to Y12. Reserve that full strip and a 2 mm margin. Use
/// closed, conservative XY bounds for the front-left cutter exclusion.
fn check_envelope(print: &slicer::PrintPlan, code: &Gcode, [dx, dy]: [i64; 2]) -> Result<()> {
    for (from, m) in print.segments() {
        let r = (m.width_um + 1) / 2;
        let (a, b) = ([from[0] - dx, from[1] - dy], [m.to[0] - dx, m.to[1] - dy]);
        let low = std::array::from_fn(|i| a[i].min(b[i]) - r);
        check_box(low, std::array::from_fn(|i| a[i].max(b[i]) + r))?;
    }
    // The plan ends with the last path, but Studio's order goes on.
    let last = print.moves.last().map_or([0; 3], |m| m.to);
    let mut at = [last[0] - dx, last[1] - dy];
    let um = |mm: f64| (mm * 1000.).round() as i64;
    let departure = (0..code.line_count()).filter(|&i| code.frame_for_line(i) == Some(slicer::Frame::Departure));
    for instruction in departure.filter_map(|i| code.line(i)).map(slicer::replay::language::parse) {
        use slicer::replay::Instruction::{Arc, Linear};
        let (Linear { motion, .. } | Arc { motion, .. }) = &instruction else { continue };
        let to: [i64; 2] = std::array::from_fn(|i| motion.xyz[i].map_or(at[i], um));
        if let Arc { arc, .. } = &instruction {
            let [i, j] = arc.center_offset;
            let r = um(i.hypot(j)) + 1;
            let center = [at[0] + um(i), at[1] + um(j)];
            check_box(center.map(|v| v - r), center.map(|v| v + r))?;
        }
        let low = std::array::from_fn(|i| at[i].min(to[i]));
        check_box(low, std::array::from_fn(|i| at[i].max(to[i])))?;
        at = to;
    }
    Ok(())
}

fn check_box(low: [i64; 2], high: [i64; 2]) -> Result<()> {
    if low[0] < 0
        || low[1] < 14000
        || high.iter().any(|&v| v > 256000)
        || (low[0] <= 18000 && low[1] <= 28000)
    {
        return Err("Compensated path enters the X1C purge strip, cutter exclusion or bed boundary".into());
    }
    Ok(())
}

#[derive(Hash)]
struct Reviewed;
impl Stage for Reviewed {
    type Input = (Artifact<Gcode>, Artifact<Result<()>>);
    type Output = Artifact<Gcode>;
    const NAME: &'static str = "Reviewed preview";
    fn settings(&self) -> String {
        "Inspection archive only".into()
    }
    fn run(&self, (code, decision): &Self::Input) -> Result<Self::Output> {
        (**decision).clone()?;
        Ok(code.clone())
    }
    fn bytes(_: &Self::Output) -> usize {
        size_of::<Artifact<Gcode>>()
    }
}

struct Prepared<'a> {
    report: Report,
    object: &'a PlateObject,
    review: Port<Result<()>>,
    reviewed: Port<Gcode>,
}

fn prepare<'a>(
    slicer: &Slicer,
    registry: &Registry,
    job: &Job,
    resolved: &Resolved,
    plate: &'a Plate,
    cancel: &AtomicBool,
) -> Result<Prepared<'a>> {
    check_profile(registry, job, resolved)?;
    let o = resolved.options;
    if plate.bed_size != o.bed_size {
        return Err("Plate size differs from the selected printer".into());
    }
    let object = single_object(plate)?;
    let plan = slicer
        .plan_in_area(
            plate,
            o.slice,
            o.strength,
            &Default::default(),
            o.planning,
            resolved.area.clone(),
        )
        .with_procedures(resolved.procedures.clone())
        .with_replay();
    let report = slicer.slice(plan, cancel)?;
    report.checked_x1c_preview()?;
    if report
        .layer_times
        .iter()
        .enumerate()
        .any(|(i, l)| l.run.layer.0 != i)
    {
        return Err("One or more model layers have no paths".into());
    }
    check_envelope(&report.machine.print, &report.gcode, o.planning.job.firmware.tool_offset_um)?;
    manifest::contact(
        &report,
        object,
        registry.printers[&job.printer].data.machine.bed_um,
    )?;
    let review = procedures::review(&report.plan).ok_or("Missing vendor procedures")?;
    let reviewed = report
        .plan
        .gcode
        .zip(&review)
        .then(Reviewed)
        .select("Reviewed listing", |code| code);
    Ok(Prepared {
        report,
        object,
        review,
        reviewed,
    })
}

/// Resolve, slice and check one coherent snapshot. These are the same ports
/// as the preview, so a warm export can reuse geometry and verified motion.
pub fn inspect(
    slicer: &Slicer,
    registry: &Registry,
    job: &Job,
    plate: &Plate,
    appearance: Appearance,
    cancel: &AtomicBool,
) -> Result<InspectionPlate> {
    let resolved = registry.resolve(job)?;
    let checked = prepare(slicer, registry, job, &resolved, plate, cancel)?;
    let Prepared {
        report,
        object,
        review,
        reviewed,
    } = checked;
    let parts = manifest::parts(registry, job, &resolved, object, &report, appearance.color)?;
    let shape = Port::source("Mesh", Artifact::new(Shape(object.mesh.clone())));
    let pictures = shape.then(Render {
        offset_um: object.offset.map(|v| (v * 1000.).round() as i64),
        bed_um: registry.printers[&job.printer].data.machine.bed_um,
        color: appearance.color,
        pick_id: manifest::PICK_ID,
    });
    let config = Port::source("Plate metadata", Artifact::new(parts));
    let archive = reviewed.zip(&pictures.zip(&config)).then(Pack);
    let run = slicer.engine.evaluate(&archive, cancel)?;
    Ok(InspectionPlate {
        thumbnails: run.stats(&pictures.node),
        procedures: run.stats(&review.node),
        packing: run.stats(&archive.node),
        data: run.value,
        warning: open_bridges(&report),
        report,
    })
}

fn compare(read: &mut impl Read, expected: &[u8]) -> Result<()> {
    let mut buffer = [0; 16384];
    for chunk in expected.chunks(buffer.len()) {
        let target = &mut buffer[..chunk.len()];
        read.read_exact(target).map_err(err)?;
        if target != chunk {
            return Err("Plate bytes differ from the checked source".into());
        }
    }
    if read.read(&mut buffer[..1]).map_err(err)? != 0 {
        return Err("Trailing plate bytes".into());
    }
    Ok(())
}

type Contents<'a> = Vec<(&'static str, &'a [u8])>;

fn verify(bytes: &[u8], entries: &Contents<'_>) -> Result<()> {
    let mut package = ZipArchive::new(Cursor::new(bytes)).map_err(err)?;
    if package.len() != entries.len() {
        return Err("Incorrect plate entry count".into());
    }
    for (name, data) in entries {
        let mut file = package.by_name(name).map_err(err)?;
        if file.size() != data.len() as u64 {
            return Err(format!("Incorrect size for {name}"));
        }
        compare(&mut file, data).map_err(|e| format!("{name} · {e}"))?;
    }
    Ok(())
}

#[derive(Hash)]
struct Pack;
impl Stage for Pack {
    type Input = (Artifact<Gcode>, Artifact<(Artifact<Images>, Artifact<Parts>)>);
    type Output = Vec<u8>;
    const NAME: &'static str = "Pack plate";
    fn settings(&self) -> String {
        "Single plate · Deflate · read back all parts".into()
    }
    fn run(&self, (code, metadata): &Self::Input) -> Result<Self::Output> {
        let (pictures, parts) = &**metadata;
        let gcode = code.as_str().as_bytes();
        // This digest is the format's required sidecar, not an authenticity check.
        let digest = format!("{:032X}", u128::from_be_bytes(Md5::digest(gcode).into()));
        let mut entries: Contents<'_> = parts
            .0
            .iter()
            .map(|(name, data)| (*name, data.as_bytes()))
            .collect();
        entries.extend(pictures.files.iter().map(|(name, data)| (*name, data.as_slice())));
        entries.push((CHECKSUM, digest.as_bytes()));
        entries.push((GCODE, gcode));
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &entries {
            zip.start_file(*name, options).map_err(err)?;
            zip.write_all(data).map_err(err)?;
        }
        let bytes = zip.finish().map_err(err)?.into_inner();
        verify(&bytes, &entries)?;
        Ok(bytes)
    }
    fn bytes(out: &Vec<u8>) -> usize {
        out.capacity()
    }
}

#[cfg(test)]
mod tests;
