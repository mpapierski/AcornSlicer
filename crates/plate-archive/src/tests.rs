use super::*;
use mesh::Mesh;
use profiles::{Id, OptionKey};
use std::path::PathBuf;

fn block() -> Plate {
    let mut plate = Plate::new([256.; 2]);
    plate
        .add("part <'&\">.stl", Mesh::cuboid([0.; 3], [20., 20., 5.]))
        .unwrap();
    plate
}

fn read_rgba(data: &[u8], side: u32) -> Vec<u8> {
    let mut reader = png::Decoder::new(Cursor::new(data)).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(
        (info.width, info.height, info.color_type),
        (side, side, png::ColorType::Rgba)
    );
    buf
}

#[test]
fn thumbnails_share_placement_and_pick_index_and_archive_verifies_every_byte() {
    let p = block();
    let shape = Shape(p.objects()[0].mesh.clone());
    let images = Render {
        offset_um: [30000, 40000],
        bed_um: [256000; 2],
        color: [10, 255, 140],
        pick_id: 0x10203,
    }
    .run(&shape)
    .unwrap();
    for (i, (_, data)) in images.files.iter().enumerate() {
        let rgba = read_rgba(data, if i == 1 { 128 } else { 512 });
        assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        if i >= 3 {
            for (p, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
                let present = (60..100).contains(&(p % 512)) && (392..432).contains(&(p / 512));
                assert_eq!(pixel[3] > 0, present);
                if i == 4 && present {
                    assert_eq!(*pixel, [3, 2, 1, 255]);
                }
            }
        }
    }
    let parts = Parts(vec![("metadata", "test".into())]);
    let data = Artifact::new((Artifact::new(images), Artifact::new(parts)));
    let archive = Pack.run(&(Artifact::default(), data.clone())).unwrap();
    let mut entries: Contents = vec![
        ("metadata", b"test"),
        (GCODE, b""),
        (CHECKSUM, b"D41D8CD98F00B204E9800998ECF8427E"),
    ];
    entries.extend(data.0.files.iter().map(|(name, data)| (*name, data.as_slice())));
    verify(&archive, &entries).unwrap();
    assert!(verify(&archive[..archive.len() / 2], &entries).is_err());
    entries[0].1 = b"edit";
    assert!(verify(&archive, &entries).is_err());
    entries.pop();
    assert!(verify(&archive, &entries).is_err());
    assert!(compare(&mut &b"test1"[..], b"test").is_err());
}

#[test]
fn requires_one_finite_object() {
    let mut p = block();
    let id = single_object(&p).unwrap().id;
    let copy = p.duplicate(id).unwrap();
    assert!(single_object(&p).is_err());
    p.set_visible(copy, false);
    assert_eq!(single_object(&p).unwrap().id, id);
    p.get_mut(id).unwrap().offset = [f64::NAN, 0.];
    assert!(single_object(&p).is_err());
    p.set_visible(id, false);
    assert!(single_object(&p).is_err());
}

fn manifest() -> PathBuf {
    let installed = "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json";
    std::env::var_os("SLICER_BBL_MANIFEST").map_or_else(|| installed.into(), PathBuf::from)
}

fn installed() -> Option<(Registry, Job)> {
    let path = manifest();
    if !path.is_file() && std::env::var_os("SLICER_BBL_MANIFEST").is_none() {
        return None;
    }
    let mut registry = Registry::default();
    registry.import_manifest(&path).unwrap();
    let job = registry
        .job_for(&Id::new("Bambulab", "Bambu Lab X1 Carbon 0.4 nozzle"), None)
        .unwrap();
    Some((registry, job))
}

#[test]
fn installed_export_rejects_floating_material_in_an_otherwise_grounded_object() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let mut m = Mesh::cuboid([0.; 3], [12., 12., 5.]);
    let other = Mesh::cuboid([20., 2., 2.], [27., 9., 4.]);
    m.positions.extend(other.positions);
    m.normals.extend(other.normals);
    let mut p = Plate::new([256.; 2]);
    p.add("floating", m).unwrap();
    let result = inspect(
        &Slicer::default(),
        &registry,
        &job,
        &p,
        Appearance::default(),
        &AtomicBool::new(false),
    );
    let err = result.err().expect("floating island was exportable");
    let reason = "floating · paths begin in the air · layer 11. Nothing is below them, and there are no supports yet.";
    assert_eq!(err, reason);
}

#[test]
fn installed_archive_round_trip_cache_and_no_clobber() {
    let Some((registry, mut job)) = installed() else {
        return;
    };
    let slicer = Slicer::default();
    let mut plate = block();
    let build = |plate: &Plate, job: &Job, color| {
        inspect(&slicer, &registry, job, plate, color, &AtomicBool::new(false)).unwrap()
    };
    let green = Appearance::default();
    let a = build(&plate, &job, green);
    let warm = build(&plate, &job, green);
    assert_eq!(a.packing.computed, 1);
    assert_eq!(warm.packing.reused, 1);
    assert_eq!(*a.data, *warm.data);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("block.preview.gcode.3mf");
    assert!(a.save_preview(&dir.path().join("block.gcode.3mf")).is_err());
    a.save_preview(&dest).unwrap();
    let mut zip = ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    assert_eq!(zip.len(), 17);
    let mut read = |name: &str| {
        let mut s = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    };
    assert_eq!(read(GCODE), a.report.checked_x1c_preview().unwrap());
    assert_eq!(read(CHECKSUM).len(), 32);
    let settings: serde_json::Value =
        serde_json::from_str(&read("Metadata/project_settings.config")).unwrap();
    assert_eq!(settings["line_width"], "0.42");
    assert_eq!(settings["seam_gap"], "15%");
    assert_eq!(settings["seam_position"], "aligned");
    assert_eq!(settings["seam_placement_away_from_overhangs"], "0");
    assert_eq!(settings["print_in_clockwise"], "0");
    for (field, expected) in [
        ("wipe", "1"),
        ("wipe_distance", "2"),
        ("retract_before_wipe", "0%"),
        ("z_hop", "0.4"),
        ("z_hop_types", "Auto Lift"),
        ("retract_lift_above", "0"),
        ("retract_lift_below", "249"),
    ] {
        assert_eq!(settings[field], serde_json::json!([expected]), "{field}");
    }
    let info = read("Metadata/slice_info.config");
    assert!(info.contains("part &lt;&apos;&amp;&quot;&gt;.stl"));
    assert!(info.contains("layer_ranges=\"0 24\""));
    let footprint: serde_json::Value = serde_json::from_str(&read("Metadata/plate_1.json")).unwrap();
    assert_eq!(footprint["bbox_objects"][0]["area"], 400.);
    assert_eq!(footprint["bbox_all"], serde_json::json!([118., 118., 138., 138.]));
    let red = build(&plate, &job, Appearance { color: [255, 0, 0] });
    assert_eq!(red.thumbnails.computed, 1);
    assert_eq!(red.procedures.reused, 1);
    assert_eq!(red.report.gcode.fingerprint(), a.report.gcode.fingerprint());
    assert_ne!(red.data.fingerprint(), a.data.fingerprint());
    assert!(red.save_preview(&dest).unwrap_err().ends_with("block.preview.gcode.3mf exists already. Choose a new name"));
    assert_eq!(std::fs::read(dest).unwrap(), *a.data);
    let mut opts = registry.resolve(&job).unwrap().options;
    opts.strength.walls = 3;
    job.overrides.capture(OptionKey::Walls, &opts);
    let b = build(&plate, &job, green);
    let mut fan_job = job.clone();
    assert_eq!(OptionKey::AuxiliaryFan.get(&opts), 70.);
    assert_eq!(OptionKey::AuxiliaryOffLayers.get(&opts), 1.);
    OptionKey::AuxiliaryFan.set(&mut opts, 40.);
    fan_job.overrides.capture(OptionKey::AuxiliaryFan, &opts);
    let with_fan = build(&plate, &fan_job, green);
    assert_eq!(with_fan.thumbnails.reused, 1);
    assert_eq!(with_fan.procedures.reused, 1);
    assert_eq!(with_fan.packing.computed, 1);
    assert!(with_fan.report.gcode.as_str().contains("M106 P2 S102\n"));
    assert_eq!(b.thumbnails.reused, 1);
    assert_eq!(b.procedures.reused, 1);
    assert_eq!(b.packing.computed, 1);
    let layout = &b.report.plan.composition.as_ref().unwrap().layout;
    assert_eq!(b.report.run.stats(&layout.node).reused, 1);
    assert_ne!(b.report.gcode.fingerprint(), a.report.gcode.fingerprint());
    let id = plate.objects()[0].id;
    plate.get_mut(id).unwrap().offset[0] += 10.;
    let c = build(&plate, &job, green);
    assert_eq!(c.report.plate_layout().unwrap().contacts[0].min, [128000, 118000]);
    assert_eq!(c.thumbnails.computed, 1);
    assert_eq!(c.procedures.computed, 1);
    assert_eq!(
        c.report
            .run
            .stats(&c.report.plan.branches[0].walls.node)
            .computed,
        0
    );
}

#[test]
fn installed_archive_refuses_unreviewed_profiles_and_placements() {
    let Some((mut registry, job)) = installed() else {
        return;
    };
    let slicer = Slicer::default();
    let build = |r: &Registry, j: &Job, p: &Plate| {
        inspect(&slicer, r, j, p, Appearance::default(), &AtomicBool::new(false))
            .err()
            .expect("expected rejection")
    };
    let mut plate = block();
    let mut invalid = job.clone();
    let mut opts = registry.resolve(&job).unwrap().options;
    for key in [
        OptionKey::MonotonicTop,
        OptionKey::MonotonicBottom,
        OptionKey::MonotonicSubTop,
        OptionKey::MinimumSparseArea,
    ] {
        let mut modified = job.clone();
        let mut changed = opts;
        key.set(&mut changed, 0.);
        modified.overrides.capture(key, &changed);
        assert!(build(&registry, &modified, &plate).contains("monotonic bottom"));
    }
    // Neither pattern has the direction of the other one.
    for (key, value) in [
        (OptionKey::SparsePattern, 0.),
        (OptionKey::SparsePattern, 2.),
        (OptionKey::InfillDirection, 0.),
        (OptionKey::InfillDirection, 30.),
    ] {
        let mut modified = job.clone();
        let mut changed = opts;
        key.set(&mut changed, value);
        modified.overrides.capture(key, &changed);
        assert!(build(&registry, &modified, &plate).contains("requires a grid at 45°"));
    }
    for speed in [0., 11.] {
        let mut unsafe_job = job.clone();
        let mut unsafe_opts = opts;
        OptionKey::OverhangWallSpeed.set(&mut unsafe_opts, speed);
        unsafe_job
            .overrides
            .capture(OptionKey::OverhangWallSpeed, &unsafe_opts);
        assert!(build(&registry, &unsafe_job, &plate).contains("unsupported wall slowdown"));
    }
    for key in [OptionKey::OverhangHalf, OptionKey::BridgeSpeed] {
        let mut modified = job.clone();
        let mut changed = opts;
        key.set(&mut changed, 67.);
        modified.overrides.capture(key, &changed);
        assert!(build(&registry, &modified, &plate).contains("overhang and bridge speeds"));
    }
    let mut lift = job.clone();
    lift.overrides.hop_strategy = Some(slicer::HopStrategy::Normal);
    assert!(build(&registry, &lift, &plate).contains("Auto lift"));
    let mut width = job.clone();
    let mut changed = opts;
    OptionKey::LineWidth.set(&mut changed, 0.45);
    width.overrides.capture(OptionKey::LineWidth, &changed);
    assert!(build(&registry, &width, &plate).contains("base line width"));
    let mut wipe = job.clone();
    wipe.overrides.wipe = Some(false);
    assert!(build(&registry, &wipe, &plate).contains("2 mm wipe"));
    let mut retraction = job.clone();
    retraction.overrides.retract_on_layer_change = Some(false);
    assert!(build(&registry, &retraction, &plate).contains("layer retraction"));
    retraction = job.clone();
    retraction.overrides.reduce_infill_retraction = Some(false);
    assert!(build(&registry, &retraction, &plate).contains("infill reduction"));
    let mut unreinforced = job.clone();
    unreinforced.overrides.vertical_shell = Some(slicer::VerticalShell::Disabled);
    assert!(build(&registry, &unreinforced, &plate).contains("vertical shell"));
    OptionKey::AuxiliaryOffLayers.set(&mut opts, 0.);
    invalid.overrides.capture(OptionKey::AuxiliaryOffLayers, &opts);
    assert!(build(&registry, &invalid, &plate).contains("first layer off"));
    let id = plate.objects()[0].id;
    plate.get_mut(id).unwrap().offset[1] = 7.;
    assert!(build(&registry, &job, &plate).contains("purge strip"));
    plate.get_mut(id).unwrap().offset[1] = 240.;
    build(&registry, &job, &plate);
    let mut plate = block();
    plate.get_mut(id).unwrap().name = "wrong\nname".into();
    assert!(build(&registry, &job, &plate).contains("object name"));
    let plate = block();
    let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
    let start = procedures["machine_start_gcode"].clone();
    let changed = start.replacen("M400 S1", "M400 S2", 1);
    assert_ne!(&*start, changed);
    procedures.insert("machine_start_gcode".into(), changed.into());
    assert!(build(&registry, &job, &plate).contains("Unreviewed X1C startup command"));
    let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
    procedures.insert("machine_start_gcode".into(), start);
    let end = procedures["machine_end_gcode"].clone();
    let changed = end.replacen("max_layer_z + 0.5", "max_layer_z + 0.6", 1);
    assert_ne!(&*end, changed);
    procedures.insert("machine_end_gcode".into(), changed.into());
    assert!(build(&registry, &job, &plate).contains("parking height"));
    let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
    procedures.insert("machine_end_gcode".into(), end);
    // Neither another command for the picture, nor one more or less, nor all on one layer.
    let picture = procedures["time_lapse_gcode"].clone();
    for changed in [
        picture.replacen("M971 S11", "M971 S12", 1),
        picture.replacen("M971 S11", "M400\nM971 S11", 1),
        picture.replacen("M1004 S5 P1", ";", 1),
        format!("{{if layer_num == 0}}{}{{endif}}", format!("\n{picture}\n").repeat(25)),
        format!("{{if layer_num != 1}}\n{picture}\n{{endif}}"),
    ] {
        assert_ne!(&*picture, changed);
        let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
        procedures.insert("time_lapse_gcode".into(), changed.into());
        assert!(build(&registry, &job, &plate).contains("Unreviewed X1C filament or camera commands"));
        let mut without = job.clone();
        without.overrides.time_lapse = Some(false);
        inspect(&slicer, &registry, &without, &plate, Appearance::default(), &AtomicBool::new(false)).unwrap();
    }
    // A printer without pictures needs no such setting.
    let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
    procedures.remove("time_lapse_gcode");
    export_x1c(&slicer, &registry, &job, &plate, &AtomicBool::new(false)).unwrap();
    let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
    procedures.insert("time_lapse_gcode".into(), picture);
    // Studio's cooling reads the second one, which has no command.
    for text in ["M400 S1", ";not reset fan"] {
        let procedures = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
        procedures.insert("before_layer_change_gcode".into(), text.into());
        assert!(build(&registry, &job, &plate).contains("Unreviewed X1C filament or camera commands"));
    }
    registry.printers.get_mut(&job.printer).unwrap().data.firmware.air_filtration = Some(true);
    let filtered = Some(profiles::Sourced { value: true, origin: "Test".into() });
    let material = &mut registry.materials.get_mut(&job.materials[0]).unwrap().data;
    material.air_filtration = filtered;
    assert!(build(&registry, &job, &plate).contains("does not filter the air"));
    registry
        .materials
        .get_mut(&job.materials[0])
        .unwrap()
        .data
        .density_g_cm3 = None;
    assert!(build(&registry, &job, &plate).contains("Bambu PLA Basic"));
    registry
        .printers
        .get_mut(&job.printer)
        .unwrap()
        .data
        .machine
        .model_id = None;
    assert!(build(&registry, &job, &plate).contains("X1 Carbon"));
}

/// A name that cannot be used is refused before the slicing, with the name.
#[test]
fn names_of_files_are_checked_before_the_slicing() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("a.gcode"), "").unwrap();
    for (name, reason) in [
        ("a.gcode", "exists already"),
        ("a.preview.gcode", "Use a name ending in .gcode"),
        ("none/a.gcode", "is not a folder"),
    ] {
        let told = check_gcode_path(&at(name)).unwrap_err();
        assert!(told.contains(reason) && told.contains(at(name).parent().unwrap().to_str().unwrap()), "{told}");
    }
    check_gcode_path(&at("b.gcode")).unwrap();
    assert!(check_preview_path(&at("b.gcode")).unwrap_err().contains("b.gcode · Use a new name"));
    check_preview_path(&at("b.preview.gcode.3mf")).unwrap();
}

/// What the archive says beside its listing is what the listing has.
#[test]
fn installed_archive_tells_the_time_and_the_arcs_of_its_listing() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let mut disc = Mesh::new();
    let at = |i: usize, z| {
        let turn = std::f64::consts::TAU * (i % 120) as f64 / 120.;
        [10. * turn.cos() as f32, 10. * turn.sin() as f32, z]
    };
    for i in 0..120 {
        let [a, b, c, d] = [at(i, 0.), at(i, 5.), at(i + 1, 0.), at(i + 1, 5.)];
        for [p, q, r] in [[a, c, d], [a, d, b], [[0.; 3], c, a], [[0., 0., 5.], b, d]] {
            disc.push_triangle(p, q, r);
        }
    }
    let mut round = Plate::new([256.; 2]);
    round.add("disc", disc).unwrap();
    for (plate, arcs) in [(block(), false), (round, true)] {
        let cancel = AtomicBool::new(false);
        let made =
            inspect(&Slicer::default(), &registry, &job, &plate, Appearance::default(), &cancel).unwrap();
        let mut zip = ZipArchive::new(Cursor::new(&made.data[..])).unwrap();
        let mut read = |name: &str| {
            let mut s = String::new();
            zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
            s
        };
        let code = &made.report.gcode;
        let lines = code.as_str().lines().enumerate().filter(|&(i, _)| code.procedure_for_line(i).is_none());
        let turns = lines.filter(|(_, line)| line.starts_with("G2 X") || line.starts_with("G3 X")).count();
        assert_eq!(turns > 0, arcs);
        let settings: serde_json::Value =
            serde_json::from_str(&read("Metadata/project_settings.config")).unwrap();
        assert_eq!(settings["enable_arc_fitting"], if arcs { "1" } else { "0" });
        // Studio's file has whole seconds, and the listing minutes.
        let info = read("Metadata/slice_info.config");
        let start = "<metadata key=\"prediction\" value=\"";
        let seconds = info.split(start).nth(1).unwrap().split('"').next().unwrap();
        let seconds: u64 = seconds.parse().unwrap();
        let [_, total] = made.report.x1c_time().unwrap().seconds();
        assert_eq!(seconds, total as u64);
        let first = code.as_str().lines().find_map(|line| line.strip_prefix("M73 P0 R")).unwrap();
        assert_eq!(first.parse::<u64>().unwrap(), ((total + 0.5) / 60.) as u64);
    }
}

#[test]
fn installed_local_gcode_uses_the_reviewed_executable_and_refuses_stale_or_unsafe_jobs() {
    let Some((mut registry, mut job)) = installed() else {
        return;
    };
    let engine = Slicer::default();
    let cancel = AtomicBool::new(false);
    let mut plate = block();
    let base = inspect(&engine, &registry, &job, &plate, Appearance::default(), &cancel).unwrap();
    let file = export_x1c(&engine, &registry, &job, &plate, &cancel).unwrap();
    assert!(file.matches_preview(&base.report));
    assert_eq!(file.layers, 25);
    assert_eq!(file.procedures.reused, 1);
    assert_eq!(file.formatting.computed, 1);
    let warm = export_x1c(&engine, &registry, &job, &plate, &cancel).unwrap();
    assert_eq!(warm.formatting.reused, 1);
    let dir = tempfile::tempdir().unwrap();
    for invalid in ["x.preview.gcode", "x.gcode.3mf", "x.txt", "no-extension"] {
        assert!(file.save(&dir.path().join(invalid)).is_err());
        assert!(file.save_over(&dir.path().join(invalid)).is_err());
    }
    let path = dir.path().join("part.gcode");
    std::fs::write(&path, "older").unwrap();
    assert!(warm.save(&path).unwrap_err().ends_with("part.gcode exists already. Choose a new name"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "older");
    // The window asks before it replaces a file.
    file.save_over(&path).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(saved.len(), file.byte_len());
    assert!(saved.starts_with("; HEADER_BLOCK_START\n; Generated by experimental_slicer\n"));
    assert!(!saved.contains("Inspection only"));
    let body = saved
        .split_once("; EXECUTABLE_BLOCK_START\n")
        .unwrap()
        .1
        .strip_suffix("; EXECUTABLE_BLOCK_END\n")
        .unwrap();
    let preview = base.report.checked_x1c_preview().unwrap();
    assert_eq!(body, &preview[preview.find("M73 P0 R").unwrap()..]);
    assert!(body.ends_with("\nM73 P100 R0\n"));
    assert_eq!(body.matches("M73 P100").count(), 1);
    let id = plate.objects()[0].id;
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = export_x1c(&engine, &registry, &job, &plate, &cancel).unwrap();
    assert!(!moved.matches_preview(&base.report));
    let mut options = registry.resolve(&job).unwrap().options;
    options.strength.walls = 3;
    job.overrides.capture(OptionKey::Walls, &options);
    assert!(
        export_x1c(&engine, &registry, &job, &plate, &cancel)
            .err()
            .unwrap()
            .contains("geometry")
    );
    job.overrides.reset(OptionKey::Walls);
    let scripts = &mut registry.printers.get_mut(&job.printer).unwrap().meta.procedures;
    scripts.insert(
        "machine_start_gcode".into(),
        scripts["machine_start_gcode"]
            .replacen("M400 S1", "M400 S2", 1)
            .into(),
    );
    assert!(
        export_x1c(&engine, &registry, &job, &plate, &cancel)
            .err()
            .unwrap()
            .contains("Unreviewed")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
}

#[test]
fn installed_export_has_the_infill_and_the_pictures_of_studio_unless_the_job_differs() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let engine = Slicer::default();
    let cancel = AtomicBool::new(false);
    let export = |job: &Job| {
        let file = export_x1c(&engine, &registry, job, &block(), &cancel).unwrap();
        assert_eq!((file.layers, &file.warning), (25, &None));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("part.gcode");
        file.save(&path).unwrap();
        std::fs::read_to_string(path).unwrap()
    };
    let count = |text: &str, line: &str| text.lines().filter(|l| *l == line).count();
    let picture = "M971 S11 C10 O0";

    let stock = export(&job);
    assert_eq!(count(&stock, "; sparse_infill_pattern = grid"), 1);
    assert_eq!(count(&stock, "; infill_direction = 45"), 1);
    assert_eq!(count(&stock, picture), 25);
    // Only the pictures go.
    let mut without = job.clone();
    without.overrides.time_lapse = Some(false);
    let without = export(&without);
    assert_eq!(count(&without, picture), 0);
    let moves = |text: &str| {
        let lines = text.lines().filter(|line| line.starts_with("G1 ") || line.starts_with("G3 "));
        lines.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(moves(&stock), moves(&without));

    let mut lines = job.clone();
    let mut options = registry.resolve(&job).unwrap().options;
    for key in [OptionKey::SparsePattern, OptionKey::InfillDirection] {
        key.set(&mut options, 0.);
        lines.overrides.capture(key, &options);
    }
    let file = export(&lines);
    assert_eq!(count(&file, "; sparse_infill_pattern = rectilinear"), 1);
    assert_eq!(count(&file, "; infill_direction = 0"), 1);
    assert_eq!(count(&file, picture), 25);
    assert_ne!(moves(&stock), moves(&file));
}

#[test]
fn installed_export_warns_of_bridges_that_end_in_the_air() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let shelf = mesh::parse_stl(include_bytes!("../../slicer/tests/studio/shelf.stl")).unwrap();
    let slice = |part: &Mesh| {
        let mut plate = Plate::default();
        registry.resolve(&job).unwrap().update_plate(&mut plate);
        plate.add("part", part.clone()).unwrap();
        let (engine, cancel) = (Slicer::default(), AtomicBool::new(false));
        slice_preview(&engine, &registry, &job, &plate, None, &Default::default(), &cancel).unwrap()
    };
    let kinds = |preview: &Preview| {
        let warnings = &preview.report.machine.validation.warnings;
        warnings.iter().map(|warning| warning.kind).collect::<Vec<_>>()
    };
    let preview = slice(&shelf);
    assert_eq!(kinds(&preview), [slicer::WarningKind::UnsupportedBridge]);
    let landings = preview.report.run.output(&preview.report.plan.landings).unwrap();
    let file = preview.file.unwrap();
    let moves = landings.unsupported_moves.len();
    assert!(moves > 1);
    assert_eq!(file.warning, Some(format!("{moves} bridge moves have an end without support below")));
    preview.report.checked_x1c_preview().unwrap();

    // The other warnings still block it.
    let mut floating = shelf;
    let bounds = floating.bounds().unwrap();
    // The infill starts from the middle of the part, which has to stay where it is.
    for x in [bounds.min[0] - 12., bounds.max[0] + 5.] {
        let y = bounds.max[1];
        let island = Mesh::cuboid([x, y - 7., 2.], [x + 7., y, 4.]);
        floating.positions.extend(island.positions);
        floating.normals.extend(island.normals);
    }
    let floating = slice(&floating);
    let kinds = kinds(&floating);
    assert!(kinds.contains(&slicer::WarningKind::UnsupportedBridge));
    assert!(kinds.contains(&slicer::WarningKind::DetachedIsland));
    assert!(floating.file.err().unwrap().contains("paths begin in the air · layer 11"));
}

/// What is above the last path: nothing of the object, or something without room for a line.
#[test]
fn installed_export_needs_paths_on_every_layer_with_something_to_print() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let slice = |top: &[[[f32; 3]; 3]]| {
        let mut part = Mesh::cuboid([-10., -10., 0.], [10., 10., 3.]);
        top.iter().for_each(|&[a, b, c]| part.push_triangle(a, b, c));
        let mut plate = Plate::default();
        registry.resolve(&job).unwrap().update_plate(&mut plate);
        plate.add("part", part).unwrap();
        let (engine, cancel) = (Slicer::default(), AtomicBool::new(false));
        slice_preview(&engine, &registry, &job, &plate, None, &Default::default(), &cancel).unwrap()
    };
    // A column on the block.
    let column = |ring: [[f32; 2]; 3]| {
        let [a, b, c] = ring.map(|[x, y]| [x, y, 3.]);
        let [d, e, f] = ring.map(|[x, y]| [x, y, 3.2]);
        [[a, c, b], [d, e, f], [a, b, e], [a, e, d], [b, c, f], [b, f, e], [c, a, d], [c, d, f]]
    };
    let splinter = slice(&column([[0., 0.], [0.14, -0.112], [0.0702, -0.056]]));
    assert_eq!(splinter.report.layers.len(), 16);
    assert!(splinter.file.is_ok());
    let line = slice(&column([[0., 0.], [1., 0.], [2., 0.]]));
    assert_eq!(line.report.layers.len(), 15);
    assert!(line.file.is_ok());
    let needle = slice(&column([[0., 0.], [0.1, 0.], [0., 0.1]]));
    assert!(needle.file.err().unwrap().contains("a region without a path · layer 16"));
}

/// Our own limits, each with a part that is a little below it and one that is a little above it, but
/// below the others.
#[test]
fn installed_export_has_a_limit_for_each_thing_over_air() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let (engine, cancel) = (Slicer::default(), AtomicBool::new(false));
    let refusal = |parts: Vec<Mesh>| {
        let mut part = Mesh::new();
        for one in parts {
            part.positions.extend(one.positions);
            part.normals.extend(one.normals);
        }
        let mut plate = Plate::new([256.; 2]);
        plate.add("part", part).unwrap();
        export_x1c(&engine, &registry, &job, &plate, &cancel).err()
    };
    // Rests on one side only.
    let shelf = |reach: f32| {
        let base = Mesh::cuboid([0.; 3], [12., 8., 3.]);
        refusal(vec![base, Mesh::cuboid([0., 0., 3.], [12. + reach, 8., 4.])])
    };
    // Between two piers.
    let beam = |gap: f32| {
        let [left, right] = [0., 8. + gap].map(|x| Mesh::cuboid([x, 0., 0.], [x + 8., 10., 3.]));
        refusal(vec![left, right, Mesh::cuboid([0., 0., 3.], [16. + gap, 10., 4.])])
    };
    // A square with a square hole.
    let frame = |side: f32, hole: f32, [low, high]: [f32; 2]| {
        let corner = |i: usize, side: f32, z| {
            let [x, y] = [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]][i % 4];
            [x * side, y * side, z]
        };
        let mut mesh = Mesh::new();
        for i in 0..4 {
            let around = [(i, side), (i + 1, side), (i + 1, hole), (i, hole)];
            let [a, b, c, d] = around.map(|(i, side)| corner(i, side, low));
            let [e, f, g, h] = around.map(|(i, side)| corner(i, side, high));
            for [p, q, r, s] in [[a, d, c, b], [e, f, g, h], [a, b, f, e], [c, d, h, g]] {
                mesh.push_triangle(p, q, r);
                mesh.push_triangle(p, r, s);
            }
        }
        mesh
    };
    // Over a wide hole is a narrow one, whose walls have nothing below all around.
    let roof = |hole: f32| refusal(vec![frame(24., 12., [0., 3.]), frame(24., hole, [3., 4.])]);
    for (below, above, reason) in [
        (shelf(2.9), shelf(3.1), "part · lines go too far over air · layer 16. More than 3 mm"),
        (beam(14.2), beam(14.8), "Unsupported fill run of 14."),
        (roof(3.3), roof(3.6), "Unsupported wall run of 19."),
    ] {
        assert_eq!(below, None, "{reason}");
        let above = above.expect(reason);
        assert!(above.starts_with(reason), "{above}");
    }
}

#[test]
fn installed_air_span_must_fit_the_checked_envelope_and_follow_the_banks() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let (registry, job) = (&registry, &job);
    let engine = Slicer::default();
    let cancel = AtomicBool::new(false);
    let beam = |gap: f32| {
        let mut mesh = Mesh::cuboid([0.; 3], [12., 15., 3.]);
        for part in [
            Mesh::cuboid([12. + gap, 0., 0.], [24. + gap, 15., 3.]),
            Mesh::cuboid([0., 0., 3.], [24. + gap, 15., 5.]),
        ] {
            mesh.positions.extend(part.positions);
            mesh.normals.extend(part.normals);
        }
        let mut p = Plate::new([256.; 2]);
        p.add("beam", mesh).unwrap();
        p
    };
    let small = beam(10.);
    let checked = inspect(&engine, registry, job, &small, Appearance::default(), &cancel).unwrap();
    let b = &checked.report.plan.branches[0];
    let layer = slicer::LayerId(15);
    let lines = &checked.report.plate.objects[0].external_bridges[layer.0];
    let along = |[a, b]: slicer::Segment| (b[0] - a[0]).abs() > 9_000 && a[1] == b[1];
    assert!(lines.segments().filter(|s| along(s.0)).count() > 20);
    assert!(lines.segments().all(|(s, _)| along(s) || (s[1][0] - s[0][0]).abs() < 1_000));
    let audit = checked
        .report
        .run
        .layer_output(&b.support.islands, layer)
        .unwrap();
    assert!((9500..=9700).contains(&audit.free_line_um));
    export_x1c(&engine, registry, job, &small, &cancel).unwrap();
    let large = beam(40.);
    let preview = slice_preview(
        &engine,
        registry,
        job,
        &large,
        None,
        &Default::default(),
        &cancel,
    )
    .unwrap();
    preview.report.checked_x1c_preview().unwrap();
    let graph = preview.report.plan.export.as_ref().unwrap();
    let reason = preview.file.err().unwrap();
    assert_eq!(
        preview.report.run.output(&graph.checked).unwrap().as_ref().err(),
        Some(&reason)
    );
    assert_eq!(
        preview.report.run.output(&graph.file).unwrap().as_ref().err(),
        Some(&reason)
    );
    assert!(
        graph
            .gates
            .iter()
            .all(|gate| preview.report.run.stats(&gate.node).logical == 1)
    );
    let error = export_x1c(&engine, registry, job, &large, &cancel)
        .err()
        .unwrap();
    assert!(error.contains("span"), "{error}");
    assert_eq!(reason, error);
}

/// A bundle of only the presets of the job, where the one of this kind has a setting of its own.
fn local(job: &Job, kind: &str, key: &str, value: &str) -> Registry {
    use serde_json::{Value, json};
    let read = |path: &std::path::Path| -> Value { serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap() };
    let from = manifest();
    let mut list = read(&from);
    let to = tempfile::tempdir().unwrap();
    let presets = [
        ("machine_model", "Bambu Lab X1 Carbon"),
        ("machine", &*job.printer.name),
        ("process", &*job.process.name),
        ("filament", &*job.materials[0].name),
    ];
    for (of, name) in presets {
        let entries = std::mem::take(&mut list[format!("{of}_list")]);
        let mut names = vec![name.to_owned()];
        let mut kept = Vec::new();
        while let Some(name) = names.pop() {
            let entry = entries.as_array().unwrap().iter().find(|entry| entry["name"] == name).unwrap();
            let path = entry["sub_path"].as_str().unwrap();
            let mut doc = read(&from.with_extension("").join(path));
            for parents in [&doc["inherits"], &doc["include"]] {
                let parents = parents.as_array().cloned().unwrap_or_else(|| vec![parents.clone()]);
                names.extend(parents.iter().filter_map(Value::as_str).filter(|name| !name.is_empty()).map(str::to_owned));
            }
            if of == kind && kept.is_empty() {
                doc[key] = json!(value);
            }
            let path = to.path().join("BBL").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, doc.to_string()).unwrap();
            kept.extend((!kept.contains(entry)).then(|| entry.clone()));
        }
        list[format!("{of}_list")] = json!(kept);
    }
    let manifest = to.path().join("BBL.json");
    std::fs::write(&manifest, list.to_string()).unwrap();
    let mut registry = Registry::default();
    registry.import_manifest(&manifest).unwrap();
    assert!(registry.diagnostics.is_empty(), "{:?}", registry.diagnostics);
    registry
}

/// The options do not show it, and the file would not have what the preset asks for.
#[test]
fn installed_export_refuses_presets_with_a_setting_that_only_studio_prints() {
    let Some((_, job)) = installed() else {
        return;
    };
    let engine = Slicer::default();
    let plate = block();
    let export = |kind, key, value| {
        let registry = local(&job, kind, key, value);
        export_x1c(&engine, &registry, &job, &plate, &AtomicBool::new(false)).err()
    };
    for (kind, key, value) in [
        ("process", "enable_support", "0"),
        // This is no setting of the print.
        ("filament", "compatible_printers_condition", "nozzle_diameter[0]==0.4"),
    ] {
        assert_eq!(export(kind, key, value), None, "{key}");
    }
    for (kind, key, value) in [
        ("process", "enable_support", "1"),
        ("process", "enforce_support_layers", "3"),
        ("machine", "use_firmware_retraction", "1"),
        ("filament", "filament_shrink", "99%"),
    ] {
        let error = export(kind, key, value).expect(key);
        assert!(error.ends_with(&format!("than we do: Unsupported {key} · {value}")), "{error}");
    }
}

#[test]
fn export_rechecks_bounds_even_when_mesh_and_motion_are_cached() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let engine = Slicer::default();
    let mut plate = block();
    let id = plate.objects()[0].id;
    let cancel = AtomicBool::new(false);
    let slice =
        |p: &Plate| slice_preview(&engine, &registry, &job, p, None, &Default::default(), &cancel).unwrap();
    let original = slice(&plate);
    original.file.unwrap();
    plate.get_mut(id).unwrap().local_bounds.max[0] += 1.;
    let edited = slice(&plate);
    assert_eq!(
        edited
            .report
            .run
            .stats(&edited.report.plan.branches[0].cut.node)
            .reused,
        1
    );
    assert_eq!(
        edited.report.machine.print.fingerprint(),
        original.report.machine.print.fingerprint()
    );
    assert!(edited.file.err().unwrap().contains("Invalid mesh"));
    plate.get_mut(id).unwrap().local_bounds.max[0] -= 1.;
    assert!(slice(&plate).file.is_ok());
}

#[test]
fn export_is_a_leaf_of_the_preview_and_local_strength_cannot_be_discarded() {
    let Some((registry, job)) = installed() else {
        return;
    };
    let engine = Slicer::default();
    let plate = block();
    let cancel = AtomicBool::new(false);
    let slice = |overrides: &std::collections::HashMap<_, _>| {
        slice_preview(&engine, &registry, &job, &plate, None, overrides, &cancel).unwrap()
    };
    let fresh = slice(&Default::default());
    let file = fresh.file.unwrap();
    assert!(file.matches_preview(&fresh.report));
    let graph = fresh.report.plan.export.as_ref().unwrap();
    assert_eq!(
        graph.checked.node.inputs[0].inputs[0].id,
        fresh.report.plan.gcode.node.id
    );
    assert_eq!(graph.file.node.inputs[0].id, graph.checked.node.id);
    for gate in &graph.gates {
        assert!(fresh.report.run.output(gate).unwrap().is_ok());
        assert_eq!(fresh.report.run.stats(&gate.node).computed, 1);
    }
    let warm = slice(&Default::default());
    assert!(warm.report.run.stage_stats().all(|stats| stats.computed == 0));
    let overrides = std::collections::HashMap::from([(
        plate.objects()[0].id,
        slicer::Overrides {
            walls: Some(3),
            ..Default::default()
        },
    )]);
    let custom = slice(&overrides);
    assert_eq!(custom.report.plan.branches[0].strength.walls, 3);
    assert!(custom.file.err().unwrap().contains("global strength"));
    assert!(!file.matches_preview(&custom.report));
    for settings in [
        slicer::Overrides {
            slice_closing_radius_um: Some(0),
            ..Default::default()
        },
        slicer::Overrides {
            monotonic_sub_top: Some(false),
            ..Default::default()
        },
        slicer::Overrides {
            monotonic_bottom: Some(false),
            ..Default::default()
        },
        slicer::Overrides {
            top_pattern: Some(slicer::TopPattern::Rectilinear),
            ..Default::default()
        },
        slicer::Overrides {
            minimum_sparse_area_milli_mm2: Some(0),
            ..Default::default()
        },
        slicer::Overrides {
            vertical_shell: Some(slicer::VerticalShell::Partial),
            ..Default::default()
        },
        slicer::Overrides {
            detect_narrow_internal_solid_infill: Some(false),
            ..Default::default()
        },
        slicer::Overrides {
            detect_floating_vertical_shell: Some(false),
            ..Default::default()
        },
    ] {
        let local = slice(&[(plate.objects()[0].id, settings)].into());
        assert!(local.file.err().unwrap().contains("global strength"));
    }
    let restored = slice(&Default::default());
    assert!(restored.file.unwrap().matches_preview(&fresh.report));
    assert!(restored.report.run.stage_stats().all(|stats| stats.computed == 0));
}

#[test]
fn installed_export_sees_the_way_after_the_last_path() {
    let Some((registry, job)) = installed() else {
        return;
    };
    // The last path is a ridge on the front edge.
    let mut mesh = Mesh::cuboid([0.; 3], [16.13, 14., 1.2]);
    let ridge = Mesh::cuboid([0., 0., 1.2], [16.13, 0.8, 1.4]);
    mesh.positions.extend(ridge.positions);
    mesh.normals.extend(ridge.normals);
    let export = |[x, y]: [f64; 2]| {
        let mut plate = Plate::default();
        registry.resolve(&job).unwrap().update_plate(&mut plate);
        let id = plate.add("ridge", mesh.clone()).unwrap();
        let object = plate.get_mut(id).unwrap();
        (object.offset[0], object.offset[1]) = (x, y);
        export_x1c(&Slicer::default(), &registry, &job, &plate, &AtomicBool::new(false))
    };
    assert!(export([40., 60.]).is_ok());
    // Its paths are beside the cutter, but the nozzle rises on a spiral that is not.
    let refused = export([3., 30.05]).err().expect("expected rejection");
    assert!(refused.contains("cutter exclusion"), "{refused}");
}
