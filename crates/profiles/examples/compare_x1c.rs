//! Compare model-only motion against a local, single-filament Bambu Studio
//! reference. Print statistics as JSON. No G-code files or devices are written.
use mesh::{Plate, parse_stl};
use profiles::Registry;
use serde_json::{Value, json};
use slicer::{
    Fill, MoveKind, Report, Slicer,
    replay::{Instruction, State, language},
};
use std::{collections::BTreeMap, env, fs, path::PathBuf, sync::atomic::AtomicBool};

#[derive(Default)]
struct Totals {
    moves: usize,
    arcs: usize,
    short: usize,
    path: f64,
    filament: f64,
}
impl Totals {
    fn value(&self) -> Value {
        json!({
            "segments": self.moves,
            "under_0_1_mm": self.short,
            "arcs": self.arcs,
            "path_mm": self.path,
            "filament_mm": self.filament,
        })
    }
}

fn model(text: &str, report: Option<&Report>, draw: &[usize]) -> Result<Value, String> {
    let mut state = State::default();
    let mut feature = "Unclassified";
    let mut layer = 0;
    let mut active = false;
    let mut total = Totals::default();
    let mut roles = BTreeMap::<&str, Totals>::new();
    let mut layers = BTreeMap::<usize, Totals>::new();
    let mut paths = BTreeMap::<usize, BTreeMap<&str, Vec<Vec<f64>>>>::new();
    let mut breakdown = BTreeMap::<usize, BTreeMap<&str, f64>>::new();
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut travel = Totals::default();
    let mut pending = Totals::default();
    let mut retracted = false;
    let mut retracts = 0;
    let mut pending_retracts = 0;
    let mut missing_lengths = 0;
    let mut invalid = 0;
    let mut unknown = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let op = language::parse(line);
        let step = state.apply(&op);
        if let Some(r) = report {
            let Some(i) = r.gcode.move_for_line(n) else {
                continue;
            };
            let m = &r.machine.print.moves[i];
            feature = match m.kind {
                MoveKind::Travel => "Travel",
                MoveKind::Wall { depth: 0 } => "Outer wall",
                MoveKind::Wall { .. } => "Inner wall",
                MoveKind::Line(Fill::Bottom) => "Bottom",
                MoveKind::Line(Fill::Top) => "Top",
                MoveKind::Line(Fill::Sparse) => "Sparse infill",
            };
            layer = m.layer.0 + 1;
        } else {
            if line == "; CHANGE_LAYER" {
                layer += 1;
                active = true;
            }
            if let Some(role) = line.strip_prefix("; FEATURE: ") {
                feature = role;
                if role == "Custom" {
                    active = false;
                }
            }
            if line == "; MACHINE_END_GCODE_START" {
                break;
            }
            if !active {
                continue;
            }
        }
        let arc = matches!(op, Instruction::Arc { .. });
        match op {
            Instruction::Invalid(_) => {
                invalid += 1;
                continue;
            }
            Instruction::Unknown(_) => {
                *unknown
                    .entry(line.split_whitespace().next().unwrap_or("?"))
                    .or_insert(0usize) += 1;
                continue;
            }
            Instruction::Arc { .. } | Instruction::Linear { .. } => {}
            _ => continue,
        }
        let e = step
            .delta_e
            .ok_or_else(|| format!("Unknown extrusion at line {}", n + 1))?;
        if e < 0. && !retracted && total.moves > 0 {
            pending_retracts += 1;
        }
        if e != 0. {
            retracted = e < 0.;
        }
        let Some(distance) = step.distance else {
            missing_lengths += 1;
            continue;
        };
        if distance == 0. {
            continue;
        }
        if e <= 0. {
            if total.moves != 0 {
                pending.short += usize::from(distance < 0.1);
                pending.moves += 1;
                pending.arcs += usize::from(arc);
                pending.path += distance;
            }
            continue;
        }
        // Exclude the approach from the purge line and the final park.
        travel.short += pending.short;
        travel.path += pending.path;
        travel.moves += pending.moves;
        travel.arcs += pending.arcs;
        pending = Totals::default();
        retracts += pending_retracts;
        pending_retracts = 0;
        if draw.contains(&layer) {
            // XY endpoints, optionally followed by I, J and the clockwise flag.
            let mut segment = Vec::new();
            for xyz in [step.before.xyz, step.after.xyz] {
                segment.push(xyz[0].ok_or("Missing X")?);
                segment.push(xyz[1].ok_or("Missing Y")?);
            }
            if let Instruction::Arc { arc, .. } = op {
                segment.extend(arc.center_offset);
                segment.push(f64::from(arc.clockwise));
            }
            paths
                .entry(layer)
                .or_default()
                .entry(feature)
                .or_default()
                .push(segment);
        }
        *breakdown.entry(layer).or_default().entry(feature).or_default() += e;
        for xyz in [step.before.xyz, step.after.xyz] {
            for (i, c) in xyz.into_iter().enumerate() {
                if let Some(v) = c {
                    min[i] = min[i].min(v);
                    max[i] = max[i].max(v);
                }
            }
        }
        for t in [
            &mut total,
            roles.entry(feature).or_default(),
            layers.entry(layer).or_default(),
        ] {
            t.short += usize::from(distance < 0.1);
            t.moves += 1;
            t.arcs += usize::from(arc);
            t.path += distance;
            t.filament += e;
        }
    }
    if total.moves == 0 {
        return Err(
            "No model deposition found. Expected a Bambu Studio plate G-code file with layer markers."
                .into(),
        );
    }
    let roles: BTreeMap<_, _> = roles.into_iter().map(|(k, v)| (k, v.value())).collect();
    let layers: BTreeMap<_, _> = layers.into_iter().map(|(k, v)| (k, v.value())).collect();
    Ok(json!({
        "deposition": total.value(),
        "travel": travel.value(),
        "retractions": retracts,
        "unknown_body_opcodes": unknown,
        "invalid": invalid,
        "unresolved_lengths": missing_lengths,
        "lines": text.lines().count(),
        "paths_xy": paths,
        "endpoint_bounds_mm": [min, max],
        "feature_filament_by_layer_mm": breakdown,
        "features": roles,
        "layers": layers,
    }))
}

fn main() -> Result<(), String> {
    let mut paths = env::args_os().skip(1);
    let stl = paths
        .next()
        .ok_or("Pass a model STL and a reference plate G-code file")?;
    let reference = paths.next().ok_or("Missing Bambu Studio G-code")?;
    let draw = paths
        .map(|s| {
            s.to_string_lossy()
                .parse::<usize>()
                .map_err(|e| format!("Invalid layer number: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let manifest = env::var_os("SLICER_BBL_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
    let mut registry = Registry::default();
    registry.import_manifest(&manifest)?;
    let id = registry
        .printers
        .keys()
        .find(|id| id.name.as_ref() == "Bambu Lab X1 Carbon 0.4 nozzle")
        .ok_or("Missing X1C 0.4 preset")?;
    let job = registry.job_for(id, None)?;
    let resolved = registry.resolve(&job)?;
    let o = resolved.options;
    eprintln!(
        "{} · {} · {} · {:?} · {:?} · {:?}",
        id.name, job.process.name, job.materials[0].name, resolved.bed_surface, o.slice, o.strength
    );
    let mut plate = Plate::new(o.bed_size);
    plate
        .add(
            "model",
            parse_stl(&fs::read(stl).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?,
        )
        .ok_or("Empty mesh")?;
    let s = Slicer::default();
    let slice = |procedures| {
        let plan = s
            .plan_in_area(
                &plate,
                o.slice,
                o.strength,
                &Default::default(),
                o.planning,
                resolved.area.clone(),
            )
            .with_procedures(procedures)
            .with_replay();
        s.slice(plan, &AtomicBool::new(false))
    };
    let report = slice(resolved.procedures.clone())?;
    if env::var_os("SLICER_COMPARE_CACHE").is_some() {
        let mut procedures = resolved.procedures;
        for edit in [false, true] {
            if edit {
                let hook = procedures
                    .hooks
                    .iter_mut()
                    .find(|h| h.name.as_ref() == "machine_end_gcode")
                    .ok_or("Missing shutdown procedure")?;
                hook.source = format!("{}\n; test edit", hook.source).into();
            }
            let next = slice(procedures.clone())?;
            let replay = next.plan.replay.as_ref().unwrap();
            for node in [
                &next.plan.print.node,
                &next.plan.gcode.node,
                &replay.parse.node,
                &replay.replay.node,
                &replay.check.node,
            ] {
                eprintln!("Shutdown edit {edit} · {} {:?}", node.name, next.run.stats(node));
            }
        }
    }
    let checks = report.checks().unwrap();
    if checks.blocked {
        return Err(report.gcode.diagnostics.join(", "));
    }
    eprintln!(
        "Checked {} moves / {} commands · {} errors · {} unknown effects",
        checks.checked_moves,
        checks.checked_commands,
        checks.errors(),
        checks.unknowns()
    );
    for issue in &checks.issues {
        eprintln!(
            "{:?} x{} L{} {} · {}",
            issue.severity,
            issue.count,
            issue.line + 1,
            issue.message,
            report.gcode.line(issue.line).unwrap_or_default()
        );
    }
    let mut ours = model(report.gcode.as_str(), Some(&report), &draw)?;
    ours["settings"] = json!({
        "printer": id.name.as_ref(),
        "process": job.process.name.as_ref(),
        "material": job.materials[0].name.as_ref(),
        "bed": format!("{:?}",resolved.bed_surface),
        "walls": o.strength.walls,
        "sparse_percent": o.strength.density.percent(),
        "sparse_pattern": "alternating rectilinear",
        "top_layers": o.strength.top_layers,
        "bottom_layers": o.strength.bottom_layers,
        "layer_height": o.slice.layer_height,
    });
    ours["estimated_seconds"] = json!(report.run.value.seconds());
    ours["planned_filament_mm"] = json!(report.run.value.filament_mm);
    ours["planned_moves"] = json!(report.machine.print.moves.len());
    ours["replay_unknown_effects"] = json!(checks.unknowns());
    ours["replay_checked_commands"] = json!(checks.checked_commands);
    ours["replay_errors"] = json!(checks.errors());
    let external = fs::read_to_string(reference).map_err(|e| e.to_string())?;
    let mut reference = model(&external, None, &draw)?;
    reference["header"] = json!(
        external
            .lines()
            .filter(|line| [
                "; BambuStudio ",
                "; model printing time:",
                "; total layer number:",
                "; total filament length",
                "; max_z_height:",
                "; printer_settings_id =",
                "; filament_settings_id =",
                "; print_settings_id =",
                "; curr_bed_type =",
                "; layer_height =",
                "; wall_loops =",
                "; sparse_infill_density =",
                "; sparse_infill_pattern =",
                "; top_shell_layers =",
                "; bottom_shell_layers =",
                "; enable_arc_fitting ="
            ]
            .iter()
            .any(|key| line.starts_with(key)))
            .collect::<Vec<_>>()
    );
    println!(
        "{}",
        serde_json::to_string(&json!({"ours":ours,"bambu":reference})).unwrap()
    );
    Ok(())
}

#[test]
fn reference_excludes_procedures_and_combines_split_wipe_retractions() {
    let source = "G1 X0 Y0 Z0\nM83\nG1 X20 E2\n; CHANGE_LAYER\n; FEATURE: Inner wall\nG1 X30\nG1 X31 E1\nG1 E-0.1\nG1 X32 E-0.2\nG1 X33\nG1 E0.3\nG3 X34 Y1 I0 J1 E0.5\nG1 E-1\n; FEATURE: Custom\nG1 X0 Y0 E4";
    let m = model(source, None, &[1]).unwrap();
    assert_eq!(m["retractions"], 1);
    assert_eq!(m["travel"]["path_mm"], 2.);
    assert_eq!(m["deposition"]["filament_mm"], 1.5);
    assert_eq!(m["deposition"]["arcs"], 1);
    assert_eq!(m["paths_xy"]["1"]["Inner wall"].as_array().unwrap().len(), 2);
}
