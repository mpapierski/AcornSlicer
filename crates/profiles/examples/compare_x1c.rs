//! Compare model-only motion against a local, single-filament Bambu Studio
//! reference. Print JSON. A local viewer copy is opt-in.
use mesh::{Plate, parse_stl};
use profiles::Registry;
use serde_json::{Value, json};
use slicer::{
    Fill, MoveKind, Report, Slicer, area_mm2,
    replay::{Instruction, State, language},
};
use std::{collections::BTreeMap, env, fs, path::PathBuf, sync::atomic::AtomicBool};

#[path = "compare_x1c/curves.rs"]
mod curves;
#[path = "compare_x1c/geometry.rs"]
mod geometry;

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

// Measure transfers between moving deposits. This keeps changes in extrusion
// tessellation and Studio's arc fitting out of the endpoint comparison.
// Decompose a transfer without assuming a particular wipe direction,
// hop policy, or path tessellation. A wipe changes the departure XY.
#[derive(Clone, Copy)]
struct Crossing {
    xy: f64,
    after_wipe: f64,
    wipe: f64,
    vertical: f64,
    travel: f64,
    spiral: bool,
}

#[derive(Default)]
struct Gaps {
    count: usize,
    long: usize,
    xy: f64,
    after_wipe: f64,
    wipe: f64,
    vertical: f64,
    travel: f64,
    spirals: usize,
}
impl Gaps {
    fn add(&mut self, gap: Crossing) {
        self.count += 1;
        self.long += usize::from(gap.xy > 10.);
        self.xy += gap.xy;
        self.after_wipe += gap.after_wipe;
        self.wipe += gap.wipe;
        self.vertical += gap.vertical;
        self.travel += gap.travel;
        self.spirals += usize::from(gap.spiral);
    }

    fn value(&self) -> Value {
        json!({
            "count": self.count,
            "over_10_mm": self.long,
            "xy_mm": self.xy,
            "wipe_mm": self.wipe,
            "departure_shift_mm": self.after_wipe - self.xy,
            "vertical_mm": self.vertical,
            "remaining_detour_mm": self.travel - self.after_wipe - self.wipe - self.vertical,
            "travel_mm": self.travel,
            "spirals": self.spirals,
        })
    }
}

// Studio emits a complete rising arc. Our emitter linearizes the same
// motion. In both cases the ascent returns to its starting XY after moving
// laterally. Exclude the wipe, the planar crossing and the descent.
#[derive(Default)]
struct Rise {
    origin: Option<[f64; 2]>,
    lateral: bool,
    spiral: bool,
}
impl Rise {
    fn observe(&mut self, from: [Option<f64>; 3], to: [Option<f64>; 3], arc: bool) {
        if let ([Some(x), Some(y), Some(z)], [Some(u), Some(v), Some(w)]) = (from, to)
            && w > z
        {
            let origin = self.origin.get_or_insert([x, y]);
            self.lateral |= arc || [u, v] != [x, y];
            self.spiral |= self.lateral && [u, v] == *origin;
        } else {
            self.origin = None;
            self.lateral = false;
        }
    }
}

fn retraction_checks(r: &Report) -> Result<Value, String> {
    let mut skipped = vec![];
    let mut masks = BTreeMap::new();
    let mut walls = BTreeMap::new();
    let mut totals = [0; 6];
    let b = &r.plan.branches[0];
    let xy = r.plate.objects[0].offset_um();
    let offset = r.plan.planning.job.firmware.tool_offset_um;
    let origin = [xy[0] - offset[0], xy[1] - offset[1]];
    // Export local masks so the independent reader can test the original
    // crossing from listing coordinates without relying on planned hits.
    let mut hop_areas = BTreeMap::new();
    if let Some(areas) = &b.hop_areas {
        for i in 0..r.plate.objects[0].walls.len() {
            let mask = r
                .run
                .layer_output(areas, slicer::LayerId(i));
            // Studio's own moves have their own areas.
            if let Some(mask) = mask.filter(|mask| !mask.is_empty()) {
                hop_areas.insert(i + 1, &**mask);
            }
        }
    }
    if let Some(links) = &b.infill_links {
        let crossings = b
            .infill_crossings
            .as_ref()
            .ok_or("Missing crossing checks")?;
        let internal = b
            .internal_regions
            .as_ref()
            .ok_or("Missing internal regions")?;
        for i in 0..r.plate.objects[0].walls.len() {
            let c = r
                .run
                .layer_output(crossings, slicer::LayerId(i))
                .ok_or("Missing infill crossings")?;
            let v = r
                .run
                .layer_output(links, slicer::LayerId(i))
                .ok_or("Missing infill links")?;
            for (sum, n) in totals.iter_mut().zip([
                c.candidates,
                c.outside,
                c.crossed,
                v.short,
                v.near_wall,
                v.eligible.len(),
            ]) {
                *sum += n;
            }
        }
        let mut count = 0;
        let mut indices = r.machine.retraction.skipped.iter().copied().peekable();
        for (i, (from, m)) in r.machine.print.segments().enumerate() {
            if indices.next_if_eq(&i).is_some() {
                let layer = m.layer.0 + 1;
                let local = [from, m.to].map(|[x, y, _]| [x - xy[0], y - xy[1]]);
                skipped.push(json!([count, layer, local]));
                if let std::collections::btree_map::Entry::Vacant(entry) = masks.entry(layer) {
                    let area = r
                        .run
                        .layer_output(internal, m.layer)
                        .ok_or("Missing internal mask")?;
                    entry.insert(json!(&**area));
                    // Include the complete centerlines across seam openings.
                    let loops = &r.plate.objects[0].walls[m.layer.0].loops;
                    walls.insert(layer, loops.iter().map(|w| &w.points).collect::<Vec<_>>());
                }
            }
            count += usize::from(m.kind != MoveKind::Travel);
        }
    }
    let ret = r.plan.planning.machine.retraction;
    let p = r.plan.planning;
    let routes = r.run.output(&r.plan.transfers).ok_or("Missing transfer routes")?;
    let deposits = r
        .run
        .output(&r.plan.deposits)
        .ok_or("Missing deposit plan")?;
    let wall_loops = deposits
        .wall_loops
        .iter()
        .map(|r| [r.start, r.end])
        .collect::<Vec<_>>();
    let variable_loops = deposits
        .variable_loops
        .iter()
        .map(|r| [r.start, r.end])
        .collect::<Vec<_>>();
    let top_passes = deposits
        .top_passes
        .iter()
        .map(|r| [r.start, r.end])
        .collect::<Vec<_>>();
    let lifts = routes
        .iter()
        .filter(|t| t.wipe_count != 0 || t.lift_um != 0)
        .map(|t| (t.gap.before_deposit, format!("{:?}", t.kind), t.wipe_count))
        .collect::<Vec<_>>();
    let mut checks = json!({
        "candidates":totals[0], "outside":totals[1], "crossed":totals[2],
        "short": totals[3], "near_wall":totals[4], "eligible":totals[5],
        "minimum_um":ret.min_travel_um, "distance_um":ret.distance_um, "speed_mm_s":ret.speed_mm_s,
        "line_width_um":p.widths.base_um, "hop_areas_um":hop_areas,
        "hop_um":p.hop.height_um,"hop_strategy":format!("{:?}",p.hop.strategy),"above_um":p.hop.above_um,"below_um":p.hop.below_um,
        "wipe_um":if p.wipe.enabled{p.wipe.distance_um}else{0},"before_percent":p.wipe.before_percent,
        "top_passes":top_passes,
        "wall_loops":wall_loops, "variable_loops":variable_loops, "lifts":lifts, "origin_um":origin, "skipped":skipped, "internal_um":masks,
        "wall_proximity_um":p.wall_proximity_um(), "walls_um":walls
    });
    if p.travel == slicer::Travel::Direct {
        checks["top_links"] = json!(
            routes
                .iter()
                .filter(|t| t.is_top_link())
                .map(|t| t.gap.before_deposit)
                .collect::<Vec<_>>()
        );
    }
    Ok(checks)
}

fn support_checks(report: &Report) -> Result<Value, String> {
    let mut objects = vec![];
    for b in &report.plan.branches {
        let support = b.support.as_ref().ok_or("Missing support checks")?;
        let mesh = report.run.output(&support.mesh).ok_or("Missing shell audit")?;
        let mut layers = vec![];
        for i in 0..report.run.output(&b.cut).ok_or("Missing cuts")?.layers.len() {
            let id = slicer::LayerId(i);
            let audit = report
                .run
                .layer_output(&support.islands, id)
                .ok_or("Missing layer audit")?;
            let shell = if let Some(v) = &b.vertical_shell {
                let mask = report
                    .run
                    .layer_output(&v.mask, id)
                    .ok_or("Missing vertical shell mask")?;
                let before = report
                    .run
                    .layer_output(&b.fill_areas, id)
                    .ok_or("Missing original partition")?;
                let after = report
                    .run
                    .layer_output(&v.areas, id)
                    .ok_or("Missing reinforced partition")?;
                let gained = area_mm2(after.internal.as_ref().unwrap_or(&after.top))
                    - area_mm2(before.internal.as_ref().unwrap_or(&before.top));
                let removed = area_mm2(&before.sparse) - area_mm2(&after.sparse);
                if before.bottom.fingerprint() != after.bottom.fingerprint() {
                    return Err("Shell changed bottom skin".into());
                }
                json!({"mask_mm2":area_mm2(mask),"solid_gain_mm2":gained,"sparse_loss_mm2":removed})
            } else {
                Value::Null
            };
            let bands = b
                .wall_bands
                .as_ref()
                .and_then(|port| report.run.layer_output(port, id));
            let paths = report
                .run
                .layer_output(&b.solids.marked, id)
                .ok_or("Missing solid paths")?;
            let continuous = report
                .run
                .layer_output(&b.solids.paths, id)
                .ok_or("Missing solid chains")?;
            let narrow = b
                .solids
                .bands
                .as_ref()
                .and_then(|port| report.run.layer_output(port, id));
            let generated = if let Some(port) = &b.solids.draft {
                &report
                    .run
                    .layer_output(port, id)
                    .ok_or("Missing solid strokes")?
                    .raw
            } else {
                &**continuous
            };
            layers.push(json!({
                "variable_islands":narrow.map_or(0, |v| v.variable_islands),
                "offset_islands":narrow.map_or(0, |v| v.offset_islands),
                "filtered_islands":narrow.map_or(0, |v| v.filtered_islands),
                "solid_before_connections":generated.paths.len(),
                "solid_after_connections":continuous.paths.len(),
                "solid_chains":paths.paths.len(),
                "transverse_islands":paths.transverse_islands,
                "vertical_chains":paths.paths.iter().filter(|p|p.vertical).count(),
                "floating_edges":paths.paths.iter().flat_map(|p|&p.floating).filter(|v|**v).count(),
                "vertical_shell":shell,
                "wall_splits":bands.map_or(0,|v| v.splits),
                "layer": i+1, "regions": audit.regions, "missing": audit.missing,
                "deposits": audit.deposits, "groups": audit.groups, "detached": audit.detached, "details": audit.details,
                "free_wall_um":audit.free_wall_um, "free_line_um":audit.free_line_um,
                "reach_um": audit.max_reach_um, "unsupported_wall_moves": audit.overhangs.len(),
            }));
        }
        objects.push(json!({
            "shells": mesh.shells, "invalid_faces": mesh.invalid_faces,
            "unbalanced_edges": mesh.unbalanced_edges, "unsliced_shells": mesh.unsliced_shells,
            "layers": layers,
        }));
    }
    Ok(Value::Array(objects))
}

/// Walk the original vertices between each pair of retained vertices and
/// independently measure point-to-segment distance in floating point.
fn deviation(raw: &slicer::WallPaths, out: &slicer::WallPaths, split: bool) -> Result<f64, String> {
    let length = |p: slicer::Point, q: slicer::Point| ((p[0] - q[0]) as f64).hypot((p[1] - q[1]) as f64);
    let mut maximum = 0_f64;
    if raw.loops.len() != out.loops.len() {
        return Err("Wall count changed".into());
    }
    for (source, wall) in raw.loops.iter().zip(&out.loops) {
        if source.depth != wall.depth || source.width_um != wall.width_um {
            return Err("Wall attributes changed".into());
        }
        let mut i = 0;
        for (&a, &b) in wall.points.iter().zip(wall.points.iter().cycle().skip(1)) {
            if source.points.get(i) != Some(&a) {
                return Err("Wall vertex order changed".into());
            }
            let [dx, dy] = [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64];
            let length2 = dx * dx + dy * dy;
            if length2 == 0. {
                return Err("Degenerate wall segment".into());
            }
            i += 1;
            let mut last_t = 0.;
            let mut last = a;
            while let Some(&v) = source.points.get(i) {
                if v == b {
                    break;
                }
                let x = (v[0] - a[0]) as f64;
                let y = (v[1] - a[1]) as f64;
                let t = ((x * dx + y * dy) / length2).clamp(0., 1.);
                if split && (t <= last_t || t >= 1. || length(last, v) < 98.5) {
                    return Err(format!(
                        "Wall split reversed or too short · {a:?} to {b:?} via {last:?}, {v:?}"
                    ));
                }
                last_t = t;
                last = v;
                maximum = maximum.max((x - t * dx).hypot(y - t * dy));
                i += 1;
            }
            if split && last != a && length(last, b) < 98.5 {
                return Err("Final wall split too short".into());
            }
        }
        if i != source.points.len() {
            return Err("Incomplete wall traversal".into());
        }
    }
    Ok(maximum)
}

fn routing(report: &Report) -> Result<Value, String> {
    if report.plan.branches.iter().all(slicer::Branch::is_native) {
        return Ok(json!({"policy":"Studio"}));
    }
    if report.plan.planning.routing == slicer::Routing::Studio {
        let schedule = report
            .run
            .output(&report.plan.schedule)
            .ok_or("Missing schedule")?;
        let mut visits = Vec::new();
        for visit in schedule.iter() {
            let b = &report.plan.branches[visit.slot];
            let order = b
                .island_order
                .as_ref()
                .and_then(|port| report.run.layer_output(port, visit.layer))
                .ok_or("Missing island order")?;
            let anchors: Vec<_> = order.contours.iter().map(|r| r[0]).collect();
            visits.push(json!({
                "layer": visit.layer.0 + 1,
                "slot": visit.slot,
                "contour_anchors_um": anchors,
            }));
        }
        return Ok(json!({"policy":"Studio", "visits":visits}));
    }
    let Some(selection) = &report.plan.route_selection else {
        return Ok(Value::Null);
    };
    let selected = report
        .run
        .output(selection)
        .ok_or("Missing route selection")?;
    let schedule = report
        .run
        .output(&report.plan.schedule)
        .ok_or("Missing schedule")?;
    let mut visits = Vec::new();
    for (visit, d) in schedule.iter().zip(&selected.decisions) {
        let branch = &report.plan.branches[visit.slot];
        let routes = branch
            .route_candidates
            .as_ref()
            .and_then(|p| report.run.layer_output(p, visit.layer))
            .ok_or("Missing local route candidates")?;
        let cost = routes.costs[d.candidate];
        visits.push(json!({
            "layer": visit.layer.0 + 1, "slot": visit.slot, "candidates": routes.costs.len(),
            "kind": format!("{:?}", routes.kinds[d.candidate]),
            "selected": d.candidate, "entry_um": cost.entry, "exit_um": cost.exit,
            "incoming_mm": d.incoming_nm as f64 / 1e6,
            "internal_mm": cost.internal_nm as f64 / 1e6,
            "baseline_internal_mm": routes.costs[0].internal_nm as f64 / 1e6,
            "best_internal_mm": routes.costs.iter().map(|c| c.internal_nm).min().unwrap() as f64 / 1e6,
        }));
    }
    Ok(json!({
        "baseline_xy_mm": selected.baseline_nm as f64 / 1e6,
        "selected_xy_mm": selected.total_nm() as f64 / 1e6,
        "changed": selected.decisions.iter().filter(|d| d.candidate != 0).count(),
        "visits": visits,
    }))
}

fn aligned_seams(report: &Report) -> Result<Value, String> {
    let b = &report.plan.branches[0];
    let Some(seams) = &b.seams else {
        return Ok(Value::Null);
    };
    let alignment = report
        .run
        .output(&seams.alignment)
        .ok_or("Missing seam alignment")?;
    // Opt-in diagnostic: one JSON line per layer with every candidate's
    // object-local position and score, the initial winners and the
    // aligned result. Nothing downstream reads this file.
    if let Some(path) = env::var_os("SLICER_COMPARE_SEAMS") {
        let mut out = String::new();
        for (i, layer) in alignment.layers.iter().enumerate() {
            let scores = report
                .run
                .layer_output(&seams.scores, slicer::LayerId(i))
                .ok_or("Missing seam scores")?;
            let points: Vec<Value> = scores
                .candidates
                .points
                .iter()
                .zip(&scores.points)
                .map(|(c, s)| {
                    json!([c.perimeter, c.xy_mm[0], c.xy_mm[1], c.angle_rad, s.visibility,
                        s.overhang_mm, s.penalty])
                })
                .collect();
            let aligned: Vec<Value> = layer
                .iter()
                .map(|s| json!([s.candidate, s.position_mm[0], s.position_mm[1], s.chain]))
                .collect();
            out += &json!({
                "layer": i + 1,
                "z": scores.slice_z_mm(),
                "perimeters": scores.candidates.perimeters.iter()
                    .map(|p| json!([p.wall, p.hole, p.width_um, p.range.start, p.range.end]))
                    .collect::<Vec<_>>(),
                "points": points,
                "winners": scores.winners,
                "aligned": aligned,
            })
            .to_string();
            out.push('\n');
        }
        let chains: Vec<Value> = alignment
            .chains
            .iter()
            .map(|c| json!([c.layers.start + 1, c.layers.end, c.seed_layer.0 + 1, c.segments]))
            .collect();
        out += &json!({ "chains": chains }).to_string();
        out.push('\n');
        fs::write(&path, out).map_err(|e| format!("Seam dump: {e}"))?;
    }
    let mut candidates = 0;
    let mut external = 0;
    let mut in_chains = 0;
    let mut replaced = 0;
    let mut loops = 0;
    let mut open = 0;
    for (i, layer) in alignment.layers.iter().enumerate() {
        let id = slicer::LayerId(i);
        let scores = report
            .run
            .layer_output(&seams.scores, id)
            .ok_or("Missing seam scores")?;
        let starts = report
            .run
            .layer_output(&b.wall_starts, id)
            .ok_or("Missing wall starts")?;
        candidates += scores.points.len();
        external += layer.len();
        in_chains += layer.iter().filter(|s| s.chain.is_some()).count();
        replaced += layer
            .iter()
            .zip(&scores.winners)
            .filter(|(s, winner)| s.candidate != **winner)
            .count();
        loops += starts.loops.len();
        open += starts.loops.iter().filter(|s| s.entry != s.exit).count();
    }
    Ok(json!({
        "candidates": candidates, "external_loops": external, "in_chains": in_chains,
        "replaced_candidates": replaced, "chains": alignment.chains.len(),
        "longest_chain_layers": alignment.chains.iter().map(|chain| chain.layers.len()).max().unwrap_or(0),
        "wall_loops": loops, "open_loops": open,
    }))
}

fn check_sparse_fit(report: &Report) -> Result<Option<Value>, String> {
    let (mut original, mut printed, mut changed, mut count) = (0, 0, 0, 0);
    let (mut turns, mut splits) = (0, 0);
    for b in &report.plan.branches {
        let Some(port) = &b.sparse_walks else {
            continue;
        };
        let n = report
            .run
            .output(&b.cut)
            .ok_or("Missing cuts")?
            .layers
            .len();
        for layer in (0..n).map(slicer::LayerId) {
            let from = report
                .run
                .layer_output(port, layer)
                .ok_or("Missing sparse walk")?;
            let to = report
                .run
                .layer_output(&b.connected_infill, layer)
                .ok_or("Missing fitted infill")?;
            let mut anchors = from.anchors();
            let from = &from.paths;
            let lost = from
                .turns
                .checked_sub(to.turns)
                .ok_or("Sparse fit added a turn")?;
            if from.width_um != to.width_um || from.chains.len() + lost != to.chains.len() {
                return Err("Sparse fit changed the width or lost a stroke".into());
            }
            turns += from.turns;
            splits += lost;
            let mut output = to.chains.iter().peekable();
            for (index, p) in from.chains.iter().enumerate() {
                let mut start = p[0];
                let mut split = false;
                original += p.len() - 1;
                count += 1;
                loop {
                    let q = output.next().ok_or("Sparse fit omitted a chain")?;
                    if q.first() != Some(&start)
                        || q.len() < 2
                        || q.array_windows().any(|[a, b]| a == b)
                    {
                        return Err(
                            "Sparse fit moved a free end or emitted an empty segment".into()
                        );
                    }
                    printed += q.len() - 1;
                    if q.last() == p.last() {
                        changed += usize::from(split || p != q);
                        break;
                    }
                    // A veto must expose the exact pair of original outer
                    // crossings in traversal order. Never accept a cut at
                    // a fitted vertex or an arbitrary point on the stroke.
                    let next = output.peek().and_then(|path| path.first());
                    let found = anchors
                        .by_ref()
                        .take_while(|(i, _)| *i <= index)
                        .any(|(i, [a, b])| i == index && q.last() == Some(&a) && next == Some(&b));
                    if !found {
                        return Err("Sparse fit split away from a return's free ends".into());
                    }
                    start = *next.unwrap();
                    split = true;
                }
            }
            if output.next().is_some() {
                return Err("Sparse fit added an unaccounted chain".into());
            }
        }
    }
    Ok((count > 0).then(|| {
        json!({
            "checked_chains": count, "changed_chains": changed,
            "selected_turns": turns, "vetoed_turns": splits,
            "original_segments": original, "printable_segments": printed,
        })
    }))
}

fn wall_error(report: &Report) -> Result<Value, String> {
    // There is no outline from before Studio's own algorithms to compare their walls with.
    if report.plan.branches.iter().all(slicer::Branch::is_native) {
        return Ok(json!("not measured"));
    }
    let mut splits = 0;
    let mut split_error = 0_f64;
    let mut fitted = 0_usize;
    let mut loops = 0_usize;
    let mut section_loops = 0_usize;
    let mut sampled = 0_usize;
    let mut curve_error = 0_f64;
    let mut maximum = 0_f64;
    let mut original = 0_usize;
    let mut kept = 0_usize;
    for b in report.plan.branches.iter().filter(|b| !b.is_native()) {
        let n = report.run.output(&b.cut).ok_or("Missing cuts")?.layers.len();
        for layer in (0..n).map(slicer::LayerId) {
            let raw = report
                .run
                .layer_output(&b.raw_walls, layer)
                .ok_or("Missing raw walls")?;
            let out = report
                .run
                .layer_output(&b.walls, layer)
                .ok_or("Missing ordered walls")?;
            let count =
                |paths: &slicer::WallPaths| paths.loops.iter().map(|w| w.points.len()).sum::<usize>();
            original += count(raw);
            loops += raw.loops.len();
            sampled += count(out);
            let base = if let Some(port) = &b.wall_contours {
                let fits = report
                    .run
                    .layer_output(port, layer)
                    .ok_or("Missing Classic contours")?;
                fitted += fits.curves.len();
                section_loops += fits.section_loops;
                curve_error = curve_error.max(curves::check(raw, fits, out)?);
                &fits.retained
            } else {
                out
            };
            kept += count(base);
            maximum = maximum.max(deviation(raw, base, false)?).max(curve_error);
            if let Some(port) = &b.wall_bands {
                let bands = report
                    .run
                    .layer_output(port, layer)
                    .ok_or("Missing split walls")?;
                let delta = deviation(&bands.walls, out, true)
                    .map_err(|e| format!("Layer {} · {e}", layer.0 + 1))?;
                if delta > 0.5_f64.sqrt() + 1e-8 || count(&bands.walls) != count(out) + bands.splits
                {
                    return Err("Wall split exceeds grid rounding tolerance".into());
                }
                split_error = split_error.max(delta);
                splits += bands.splits;
            }
        }
    }
    if maximum > f64::from(report.plan.planning.wall_resolution.max_deviation_um) + 1e-8 {
        return Err(format!(
            "Wall deviation {maximum} µm exceeds configured tolerance"
        ));
    }
    Ok(json!({
        "loops": loops, "section_loops": section_loops,
        "original_segments": original, "retained_segments": kept,
        "curves": fitted, "max_curve_error_um": curve_error,
        "printable_segments": sampled, "max_deviation_um": maximum,
        "splits": splits, "max_split_error_um": split_error,
    }))
}

// Check the deposited paths independently of the polygon-based direction
// heuristic. End caps are disks. Count projected contact with the layer
// below or a wall already printed on this layer, excluding other bridges
// on this layer. This cannot establish adhesion or sag in a physical print.
fn landing_checks(r: &Report) -> Value {
    type Stroke = ([f64; 2], [f64; 2], f64, bool);
    let mut previous: Vec<Stroke> = Vec::new();
    let mut here: Vec<Stroke> = Vec::new();
    let mut layer = None;
    let mut rows = vec![];
    let mut total = 0;
    let mut missed = 0;
    let mut starts = 0;
    let mut ends = 0;
    for (from, m) in r.machine.print.segments() {
        if m.kind == MoveKind::Travel {
            continue;
        }
        let address = (m.object, m.layer.0);
        if layer != Some(address) {
            previous = std::mem::take(&mut here);
            if m.layer.0 == 0 || layer != Some((m.object, m.layer.0 - 1)) {
                previous.clear();
            }
            layer = Some(address);
        }
        let point = |p: slicer::Position| [p[0] as f64, p[1] as f64];
        let a = point(from);
        let b = point(m.to);
        let radius = m.width_um as f64 * 0.5;
        if matches!(m.kind, MoveKind::Line(Fill::Bridge | Fill::InternalBridge)) {
            total += 1;
            let gap = |[x, y]: [f64; 2]| -> Option<f64> {
                previous
                    .iter()
                    .chain(here.iter().filter(|s| s.3))
                    .map(|&([u, v], [p, q], w, _)| {
                        let (dx, dy) = (p - u, q - v);
                        let t = (((x - u) * dx + (y - v) * dy) / (dx * dx + dy * dy).max(1.)).clamp(0., 1.);
                        (x - u - dx * t).hypot(y - v - dy * t) - w - radius
                    })
                    .reduce(f64::min)
                    .map(|d| d / 1000.)
            };
            let (start, end) = (gap(a), gap(b));
            let missing = |g: Option<f64>| g.is_none_or(|d| d >= 0.);
            starts += usize::from(missing(start));
            ends += usize::from(missing(end));
            if missing(start) || missing(end) {
                missed += 1;
                rows.push(json!({"layer":m.layer.0+1,"start_gap_mm":start,"end_gap_mm":end,
                    "from_um":from,"to_um":m.to,"internal":m.kind==MoveKind::Line(Fill::InternalBridge)}));
            }
        }
        here.push((a, b, radius, m.kind.is_wall()));
    }
    json!({"lines":total,"without_contact":missed,"unsupported_starts":starts,"unsupported_ends":ends,"gaps":rows})
}

// Integrate signed polygons independently of the clipping implementation.
// Report net area error. Equal losses and overlaps could cancel.
fn bridge_checks(r: &Report) -> Result<Value, String> {
    let mut candidates = Vec::new();
    let mut rows = vec![];
    let mut max_error = 0_f64;
    let mut uncovered = 0_f64;
    for b in &r.plan.branches {
        let Some(bridge) = &b.bridges else { continue };
        let n = r.run.output(&b.cut).ok_or("Missing cuts")?.layers.len();
        for i in 0..n {
            let id = slicer::LayerId(i);
            let interior = r.run.layer_output(&b.interior, id).ok_or("Missing interior")?;
            let a = r
                .run
                .layer_output(&bridge.areas, id)
                .ok_or("Missing bridge areas")?;
            let seeds = r
                .run
                .layer_output(&bridge.candidates, id)
                .ok_or("Missing bridge candidates")?;
            if !seeds.internal.is_empty() || !seeds.external.is_empty() {
                let guides = i
                    .checked_sub(1)
                    .and_then(|l| r.run.layer_output(&bridge.guides, slicer::LayerId(l)));
                candidates.push(json!({
                    "layer": i+1, "over_air": seeds.external.len(),
                    "over_sparse_mm2": seeds.internal.iter().map(|seed| area_mm2(seed)).collect::<Vec<_>>(),
                    "preceding_sparse_chains": guides.map_or(0, |p| p.chains.len()),
                    "clipped_guide_segments": a.guide_segments,
                    "direction_samples": a.direction_samples,
                    "fine_direction_samples": a.fine_direction_samples,
                }));
            }
            let after = area_mm2(&a.top)
                + area_mm2(&a.bottom)
                + area_mm2(&a.solid)
                + area_mm2(&a.sparse)
                + area_mm2(&a.internal)
                + area_mm2(&a.external);
            max_error = max_error.max((after - area_mm2(interior)).abs());
            for (name, mask, port) in [
                ("internal", &a.internal, &bridge.internal),
                ("external", &a.external, &bridge.external),
            ] {
                if mask.is_empty() {
                    continue;
                }
                let p = r.run.layer_output(port, id).ok_or("Missing bridge paths")?;
                if p.lines.paths.is_empty() {
                    uncovered += area_mm2(mask);
                }
                let axes: Vec<_> = p.directions.iter().map(|d| d.0 as f64 / 1000.).collect();
                let widths: std::collections::BTreeSet<_> =
                    p.lines.paths.iter().map(|path| path.width_um).collect();
                rows.push(json!({
                    "layer": i + 1,
                    "type": name,
                    "area_mm2": area_mm2(mask),
                    "angle_degrees": (axes.len() == 1).then(|| axes[0]),
                    "directions_degrees": axes,
                    "widths_um": widths,
                    "chains": p.lines.paths.len(),
                    "lines": p.lines.segments().count(),
                    "split_turns": p.split_turns,
                    "omitted_extensions": p.omitted_extensions,
                    "adjusted_ends": p.adjusted_ends,
                    "without_two_solid_ends": p.without_two_landings,
                }));
            }
        }
    }
    Ok(json!({
        "max_partition_error_mm2": max_error,
        "mask_without_lines_mm2": uncovered,
        "candidates": candidates,
        "spans": rows,
    }))
}

fn model(text: &str, report: Option<&Report>, draw: &[usize]) -> Result<Value, String> {
    let mut state = State::default();
    let mut feature = "Unclassified";
    let mut approach = Vec::new();
    let mut first_feeds = BTreeMap::<&str, [f64; 2]>::new();
    let mut layer = 0;
    let mut active = false;
    let mut total = Totals::default();
    let mut setup = vec![];
    let mut acceleration = BTreeMap::<String, BTreeMap<u32, usize>>::new();
    let mut changes = BTreeMap::<u32, usize>::new();
    let mut roles = BTreeMap::<&str, Totals>::new();
    let mut layers = BTreeMap::<usize, Totals>::new();
    let mut paths = BTreeMap::<usize, BTreeMap<&str, Vec<Vec<f64>>>>::new();
    let mut breakdown = BTreeMap::<usize, BTreeMap<&str, f64>>::new();
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut travel = Totals::default();
    let mut pending = Totals::default();
    let mut previous_deposit: Option<(usize, bool, [f64; 2])> = None;
    let mut previous_role = "";
    let mut transitions = BTreeMap::<String, Gaps>::new();
    let mut rise = Rise::default();
    let mut wipe = 0.;
    let mut departure = None;
    let mut vertical = 0.;
    let mut gaps = Gaps::default();
    let mut short_gaps = Gaps::default();
    let mut runs = BTreeMap::<&str, usize>::new();
    let mut wall_gaps = Gaps::default();
    let mut wall_xy = BTreeMap::<usize, f64>::new();
    let mut entering_xy = BTreeMap::<usize, f64>::new();
    let mut layer_gaps = Gaps::default();
    // Charge the complete transfer to the next deposit, including any
    // wipe or lift before the layer marker. This lets opposite layer
    // errors be measured independently of the signed whole-job result.
    let mut arrivals = BTreeMap::<usize, (Gaps, usize)>::new();
    let mut retracted = false;
    let mut retracts = 0;
    let mut pending_retracts = 0;
    let mut missing_lengths = 0;
    let mut invalid = 0;
    let mut previous_fans = None;
    let mut fan_changes = Vec::new();
    let mut unknown = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let op = language::parse(line);
        let step = state.apply(&op);
        if let Instruction::Control(c) = op {
            if let language::Control::SharedAcceleration(s) = c {
                if active || report.is_some_and(|r| r.gcode.move_for_line(n).is_some()) {
                    *changes.entry(s).or_default() += 1;
                }
            } else {
                setup.push(line.trim());
            }
        }
        // Studio begins the transfer at its first layer marker. Our motion
        // belongs to the explicit position event, outside the body.
        let positioning = report.map_or(active && layer == 1 && total.moves == 0, |r| {
            r.gcode
                .event_for_line(n)
                .is_some_and(|i| matches!(r.job.events[i].action, slicer::JobAction::Position { .. }))
        });
        if positioning
            && let Instruction::Linear { motion, .. } = &op
            && (motion.xyz.iter().any(Option::is_some) || motion.e.is_some())
            && !(step.distance.is_some_and(|d| d > 0.) && step.delta_e.is_some_and(|e| e > 0.))
        {
            approach.push(json!({"xyz_mm": step.after.xyz, "delta_e_mm": step.delta_e, "feed_mm_min": step.after.feed}));
        }
        if let Some(r) = report {
            let Some(i) = r.gcode.move_for_line(n) else {
                continue;
            };
            let m = &r.machine.print.moves[i];
            feature = match m.kind {
                MoveKind::Travel => "Travel",
                MoveKind::OverhangWall { .. } => "Overhang wall",
                MoveKind::Wall { depth: 0 } => "Outer wall",
                MoveKind::Wall { .. } => "Inner wall",
                MoveKind::Line(Fill::Bridge) => "External bridge",
                MoveKind::Line(Fill::InternalBridge) => "Internal bridge",
                MoveKind::Line(Fill::Bottom) => "Bottom",
                MoveKind::Line(Fill::Top) => "Top",
                MoveKind::Line(Fill::Solid) => "Internal solid infill",
                MoveKind::Line(Fill::VerticalShell | Fill::FloatingShell) => {
                    "Floating vertical shell"
                }
                MoveKind::Line(Fill::Gap) => "Gap infill",
                MoveKind::Line(Fill::ThinWall) => "Outer wall",
                MoveKind::Line(Fill::Brim) => "Brim",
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
        let modal = state.controller;
        let rate = if e > 0. { modal.print } else { modal.travel };
        if let Some(rate) = rate
            && (e > 0. || total.moves > 0)
        {
            let role = if e > 0. {
                feature
            } else if e < 0. {
                "Wipe"
            } else {
                "Travel"
            };
            let phase = if layer == 1 { "first" } else { "rest" };
            *acceleration
                .entry(format!("{phase} {role}"))
                .or_default()
                .entry(rate)
                .or_default() += 1;
        }
        if e <= 0. {
            if total.moves != 0 {
                rise.observe(step.before.xyz, step.after.xyz, arc);
                if e < 0. {
                    wipe += distance;
                    let [x, y, _] = step.after.xyz;
                    departure = Some([x.ok_or("Missing wipe X")?, y.ok_or("Missing wipe Y")?]);
                } else if !arc && step.before.xyz[..2] == step.after.xyz[..2] {
                    vertical += distance;
                }
                pending.short += usize::from(distance < 0.1);
                pending.moves += 1;
                pending.arcs += usize::from(arc);
                pending.path += distance;
            }
            continue;
        }
        let fans = (step.after.fans[0], step.after.fans[2]);
        if previous_fans != Some(fans) {
            fan_changes.push(json!({"layer":layer, "part":fans.0,"auxiliary":fans.1}));
            previous_fans = Some(fans);
        }
        if layer == 1
            && let Some(feed) = step.after.feed
        {
            let speed = feed / 60.;
            let range = first_feeds.entry(feature).or_insert([speed; 2]);
            *range = [range[0].min(speed), range[1].max(speed)];
        }
        // Exclude the approach from the purge line and the final park.
        let (incoming, pairs) = arrivals.entry(layer).or_default();
        *pairs += pending_retracts;
        let wall = feature.ends_with(" wall");
        if previous_deposit.is_none() || pending.moves > 0 {
            *runs.entry(feature).or_default() += 1;
        }
        if pending.moves > 0
            && let Some((prev_layer, prev_wall, [x, y])) = previous_deposit
        {
            let [u, v, _] = step.before.xyz;
            let (u, v) = (u.ok_or("Missing gap X")?, v.ok_or("Missing gap Y")?);
            let xy = (u - x).hypot(v - y);
            let [a, b] = departure.unwrap_or([x, y]);
            let gap = Crossing {
                xy,
                after_wipe: (u - a).hypot(v - b),
                wipe,
                vertical,
                travel: pending.path,
                spiral: rise.spiral,
            };
            gaps.add(gap);
            incoming.add(gap);
            let name = if layer != prev_layer {
                "Layer change".to_owned()
            } else {
                format!("{previous_role} → {feature}")
            };
            transitions.entry(name).or_default().add(gap);
            if xy < 1. {
                short_gaps.add(gap);
            }
            if layer != prev_layer {
                layer_gaps.add(gap);
                *entering_xy.entry(layer).or_default() += xy;
            } else if wall && prev_wall {
                wall_gaps.add(gap);
                *wall_xy.entry(layer).or_default() += xy;
            }
        }
        let [x, y, _] = step.after.xyz;
        previous_role = feature;
        previous_deposit = Some((layer, wall, [x.ok_or("Missing end X")?, y.ok_or("Missing end Y")?]));
        rise = Rise::default();
        wipe = 0.;
        departure = None;
        vertical = 0.;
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
    let arrivals: BTreeMap<_, _> = arrivals
        .into_iter()
        .map(|(layer, (gaps, retracts))| {
            let mut value = gaps.value();
            value["retractions"] = json!(retracts);
            (layer, value)
        })
        .collect();
    let layers: BTreeMap<_, _> = layers.into_iter().map(|(k, v)| (k, v.value())).collect();
    Ok(json!({
        "controller_setup":setup,
        "acceleration_changes":changes,
        "moves_by_acceleration":acceleration,
        "deposition_fan_pwm":fan_changes,
        "deposition": total.value(),
        "runs_by_start_feature": runs,
        "travel": travel.value(),
        "transfers_by_feature":transitions.into_iter().map(|(k,v)|(k,v.value())).collect::<BTreeMap<_,_>>(),
        "gaps": {
            "all": gaps.value(),
            "under_1_mm": short_gaps.value(),
            "wall_to_wall": wall_gaps.value(),
            "layer_changes": layer_gaps.value(),
            "by_destination_layer": arrivals,
            "wall_to_wall_xy_mm_by_layer": wall_xy,
            "incoming_xy_mm_by_layer": entering_xy,
        },
        "retractions": retracts,
        "unknown_body_opcodes": unknown,
        "invalid": invalid,
        "unresolved_lengths": missing_lengths,
        "lines": text.lines().count(),
        "paths_xy": paths,
        "endpoint_bounds_mm": [min, max],
        "feature_filament_by_layer_mm": breakdown,
        "first_layer_feed_range_mm_s": first_feeds,
        "approach": approach,
        "features": roles,
        "layers": layers,
    }))
}

// Inspect executable procedure commands apart from the motion metrics.
// Ignore only spacing, comments and Studio's inserted time estimates.
fn procedure_comparison(r: &Report, studio: &str) -> Result<Value, String> {
    use slicer::procedures::HookKind::*;
    let command = |line: &str| {
        let s = line
            .split(';')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (!s.is_empty()).then_some(s)
    };
    let section = |start: &str, end: &str| -> Result<Vec<String>, String> {
        let (_, tail) = studio
            .split_once(start)
            .ok_or_else(|| format!("Missing Studio marker {start}"))?;
        let (body, _) = tail
            .split_once(end)
            .ok_or_else(|| format!("Missing Studio marker {end}"))?;
        Ok(body
            .lines()
            .filter_map(command)
            .filter(|s| !s.starts_with("M73 P"))
            .collect())
    };
    let mut result = json!({});
    for (name, kinds, reference) in [
        (
            "start",
            &[MachineStart][..],
            section("\n; FEATURE: Custom\n", "\n; MACHINE_START_GCODE_END")?,
        ),
        (
            "filament",
            &[FilamentStart][..],
            section("\n; filament start gcode", "\n;VT0 ")?,
        ),
        (
            "layers",
            &[LayerChange][..],
            studio
                .lines()
                .filter(|s| s.trim_start().starts_with("M73 ") || s.trim_start().starts_with("M991 "))
                .filter_map(command)
                .filter(|s| s.starts_with("M73 L") || (s.starts_with("M991 ") && s != "M991 S0 P-1"))
                .collect(),
        ),
        (
            "end",
            &[FilamentEnd, MachineEnd][..],
            section("\n; MACHINE_END_GCODE_START", "\n; EXECUTABLE_BLOCK_END")?,
        ),
    ] {
        let ours = r
            .gcode
            .procedure_lines()
            .filter(|(_, l)| kinds.contains(&l.call.kind))
            .filter_map(|(i, _)| command(r.gcode.line(i)?))
            .collect::<Vec<_>>();
        let mut mismatches =
            (0..ours.len().max(reference.len())).filter(|&i| ours.get(i) != reference.get(i));
        let count = mismatches.clone().count();
        let examples = mismatches
            .by_ref()
            .take(6)
            .map(|i| json!({"command":i+1, "ours":ours.get(i), "studio":reference.get(i)}))
            .collect::<Vec<_>>();
        result[name] =
            json!({"ours":ours.len(),"studio":reference.len(),"differences":count,"examples":examples});
    }
    Ok(result)
}

// Keep diagnostics outside the print/export UI and never overwrite a file.
// No output file exists until the complete listing has passed the checks.
fn preview(text: &str, name: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err("Use a preview name with letters, digits, underscores or hyphens".into());
    }
    let dir = PathBuf::from("target/x1c/inspection");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{name}.preview.gcode"));
    let pending = file.with_extension("partial");
    let mut output = fs::File::create_new(&pending).map_err(|e| format!("{} · {e}", pending.display()))?;
    let result = output
        .write_all(text.as_bytes())
        .and_then(|_| output.sync_all())
        .and_then(|_| fs::hard_link(&pending, &file));
    drop(output);
    fs::remove_file(&pending).map_err(|e| format!("{} · {e}", pending.display()))?;
    result.map_err(|e| format!("{} · {e}", file.display()))?;
    Ok(file)
}

fn main() -> Result<(), String> {
    let mut paths = env::args_os().skip(1).peekable();
    let listings = paths.next_if(|s| s == "--listings").is_some();
    let stl = paths
        .next()
        .ok_or("Pass a model STL or --listings and a candidate G-code file, followed by Studio G-code")?;
    let reference = paths.next().ok_or("Missing Bambu Studio G-code")?;
    let draw = paths
        .map(|s| {
            s.to_string_lossy()
                .parse::<usize>()
                .map_err(|e| format!("Invalid layer number: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if listings {
        let candidate = fs::read_to_string(stl).map_err(|e| e.to_string())?;
        let studio = fs::read_to_string(reference).map_err(|e| e.to_string())?;
        let ours = model(&candidate, None, &draw)?;
        let bambu = model(&studio, None, &draw)?;
        let geometry = geometry::compare(&Slicer::default(), candidate, studio, &draw, &ours, &bambu)?;
        println!("{}", json!({"ours":ours,"bambu":bambu,"geometry":geometry}));
        return Ok(());
    }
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
    let mut job = registry.job_for(id, None)?;
    // The references have lines along the axes. The hook is not part of the comparison.
    job.overrides.time_lapse = Some(false);
    let mut options = registry.resolve(&job)?.options;
    (options.strength.sparse_pattern, options.strength.infill_degrees) = Default::default();
    for key in [profiles::OptionKey::SparsePattern, profiles::OptionKey::InfillDirection] {
        job.overrides.capture(key, &options);
    }
    if env::var_os("SLICER_COMPARE_RAW_WALLS").is_some() {
        let mut options = registry.resolve(&job)?.options;
        options.planning.wall_resolution.max_deviation_um = 0;
        job.overrides
            .capture(profiles::OptionKey::WallResolution, &options);
    }
    if env::var_os("SLICER_COMPARE_RECTANGULAR").is_some() {
        job.overrides.bead_shape = Some(slicer::BeadShape::Rectangular);
    }
    if env::var_os("SLICER_COMPARE_NO_FOOT").is_some() {
        let mut options = registry.resolve(&job)?.options;
        options.planning.elephant_foot_um = 0;
        job.overrides.capture(profiles::OptionKey::ElephantFoot, &options);
    }
    if env::var_os("SLICER_COMPARE_SEPARATE_INFILL").is_some() {
        let mut options = registry.resolve(&job)?.options;
        options.strength.infill_connections = slicer::InfillConnections::Separate;
        job.overrides
            .capture(profiles::OptionKey::InfillConnectionLength, &options);
    }
    if env::var_os("SLICER_COMPARE_NO_OVERLAP").is_some() {
        let mut options = registry.resolve(&job)?.options;
        options.planning.infill_overlap_percent = 0;
        job.overrides
            .capture(profiles::OptionKey::InfillOverlap, &options);
    }
    let resolved = registry.resolve(&job)?;
    let mut o = resolved.options;
    if env::var_os("SLICER_COMPARE_NO_CLASSIC").is_some() {
        o.planning.classic = None;
    }
    if env::var_os("SLICER_COMPARE_NO_GAP_FILL").is_some() {
        o.planning.machine.speed.gap_mm_s = slicer::Speed::ZERO;
    }
    if env::var_os("SLICER_COMPARE_THIN_WALLS").is_some() {
        let classic = o
            .planning
            .classic
            .as_mut()
            .ok_or("Thin walls require Classic")?;
        classic.detect_thin_wall = true;
    }
    if env::var_os("SLICER_COMPARE_NO_REDUCTION").is_some() {
        o.planning.reduce_infill_retraction = false;
    }
    if env::var_os("SLICER_COMPARE_NO_VERTICAL_SHELL").is_some() {
        o.planning.vertical_shell = slicer::VerticalShell::Disabled;
    }
    if env::var_os("SLICER_COMPARE_PARTIAL_VERTICAL_SHELL").is_some() {
        o.planning.vertical_shell = slicer::VerticalShell::Partial;
    }
    if env::var_os("SLICER_COMPARE_NO_NARROW").is_some() {
        o.planning.detect_narrow_internal_solid_infill = false;
    }
    if env::var_os("SLICER_COMPARE_NO_FLOATING").is_some() {
        o.planning.detect_floating_vertical_shell = false;
    }
    if env::var_os("SLICER_COMPARE_WHOLE_WALLS").is_some() {
        o.planning.machine.speed.overhang_bands_mm_s = [slicer::Speed::ZERO; 4];
    }
    if env::var_os("SLICER_COMPARE_NO_OVERHANG_SPEED").is_some() {
        o.planning.machine.speed.overhang_wall_mm_s = None;
    }
    if env::var_os("SLICER_COMPARE_NO_BRIDGES").is_some() {
        o.planning.bridges.enabled = false;
    }
    if env::var_os("SLICER_COMPARE_BRIDGE_X").is_some() {
        o.planning.bridges.angle_degrees = 180;
    }
    if env::var_os("SLICER_COMPARE_BELOW").is_some() {
        o.planning.plane_side = mesh::PlaneSide::Below;
    }
    if env::var_os("SLICER_COMPARE_ABOVE").is_some() {
        o.planning.plane_side = mesh::PlaneSide::Above;
    }
    if env::var_os("SLICER_COMPARE_SHORTER").is_some() {
        o.planning.routing = slicer::Routing::Shorter;
    }
    if env::var_os("SLICER_COMPARE_SCANLINES").is_some() {
        o.planning.routing = slicer::Routing::Scanlines;
    }
    if env::var_os("SLICER_COMPARE_CLOSED_WALLS").is_some() {
        o.planning.seam_gap_um = 0;
    }
    if env::var_os("SLICER_COMPARE_REAR_SEAM").is_some() {
        o.planning.seam = slicer::Seam::Rear;
    }
    eprintln!(
        "{} · {} · {} · {:?} · {:?} · {:?}",
        id.name, job.process.name, job.materials[0].name, resolved.bed_surface, o.slice, o.strength
    );
    let mut plate = Plate::default();
    resolved.update_plate(&mut plate);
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
            let branch = &next.plan.branches[0];
            let mut geometry = vec![
                &branch.regions.node,
                &branch.footprint_stage,
                &branch.perimeters.node,
                &branch.fill_areas.node,
                &branch.bottom_skin.node,
                &branch.connected_infill.node,
                &branch.wall_starts.node,
                &branch.order.node,
            ];
            geometry.extend(branch.slice_closing.iter());
            if let Some(areas) = &branch.solids.areas {
                geometry.push(&areas.node);
            }
            if let Some(walks) = &branch.sparse_walks {
                geometry.push(&walks.node);
            }
            if let Some(contours) = &branch.sparse_contours {
                geometry.push(&contours.node);
            }
            if let Some(contours) = branch
                .bridges
                .as_ref()
                .and_then(|b| b.guide_contours.as_ref())
            {
                geometry.push(&contours.node);
            }
            if let Some(bands) = &branch.wall_bands {
                geometry.push(&bands.node);
            }
            if let Some(beads) = &branch.wall_beads {
                geometry.push(&beads.node);
            }
            if let Some(seams) = &branch.seams {
                geometry.push(&seams.visibility.node);
            }
            if let Some(cuts) = &branch.wall_transitions {
                geometry.push(&cuts.node);
            }
            if let Some(contours) = &branch.wall_contours {
                geometry.push(&contours.node);
            }
            if let Some(contours) = &branch.seam_contours {
                geometry.push(&contours.node);
            }
            if let Some(surfaces) = &branch.surfaces {
                geometry.push(&surfaces.node);
            }
            if let Some(gaps) = &branch.gap_fill {
                geometry.extend([
                    &gaps.areas.node,
                    &gaps.axes.node,
                    &gaps.paths.node,
                    &gaps.coverage.node,
                ]);
            }
            if let Some(top) = &branch.top_raster {
                geometry.extend([
                    &top.rows.node,
                    &top.sweep.node,
                    &top.residual.node,
                    &top.gaps.node,
                ]);
            }
            if let Some(shell) = &branch.vertical_shell {
                geometry.extend([&shell.partition.node, &shell.areas.node]);
            }
            for node in geometry {
                eprintln!(
                    "Shutdown edit {edit} · {} {:?}",
                    node.name,
                    next.run.stats(node)
                );
            }
            if let (Some(regions), Some(crossings), Some(links)) = (
                &branch.internal_regions,
                &branch.infill_crossings,
                &branch.infill_links,
            ) {
                for node in [&regions.node, &crossings.node, &links.node] {
                    eprintln!(
                        "Shutdown edit {edit} · {} {:?}",
                        node.name,
                        next.run.stats(node)
                    );
                }
            }
            if let Some(bridge) = &branch.bridges {
                for node in [
                    &bridge.candidates.node,
                    &bridge.guide_lines.node,
                    bridge.guide_node(),
                    &bridge.areas.node,
                    &bridge.proposed.node,
                    &bridge.internal.node,
                    &bridge.air_draft.node,
                    &bridge.external.node,
                ] {
                    eprintln!(
                        "Shutdown edit {edit} · {} {:?}",
                        node.name,
                        next.run.stats(node)
                    );
                }
            }
            if let Some(draft) = &branch.solids.draft {
                for node in branch.solids.bands.iter().map(|p| &p.node).chain([
                    &draft.node,
                    &branch.solids.paths.node,
                    &branch.solids.seamed.node,
                ]) {
                    eprintln!(
                        "Shutdown edit {edit} · {} {:?}",
                        node.name,
                        next.run.stats(node)
                    );
                }
            }
            if let Some(policy) = &next.plan.transfer_policy {
                for node in policy
                    .wipes
                    .iter()
                    .map(|p| &p.node)
                    .chain([&policy.decisions.node, &policy.routes.node])
                {
                    eprintln!(
                        "Shutdown edit {edit} · {} {:?}",
                        node.name,
                        next.run.stats(node)
                    );
                }
            }
            if let (Some(routes), Some(selection)) =
                (&branch.route_candidates, &next.plan.route_selection)
            {
                for node in [&routes.node, &selection.node] {
                    eprintln!(
                        "Shutdown edit {edit} · {} {:?}",
                        node.name,
                        next.run.stats(node)
                    );
                }
            }
            if let Some(islands) = &branch.island_order {
                let node = &islands.node;
                eprintln!(
                    "Shutdown edit {edit} · {} {:?}",
                    node.name,
                    next.run.stats(node)
                );
            }
            if let Some(seams) = &branch.seams {
                for node in [
                    &seams.visibility.node,
                    &seams.candidates.node,
                    &seams.scores.node,
                    &seams.alignment.node,
                    &seams.targets.node,
                    &branch.wall_starts.node,
                    &branch.order.node,
                ] {
                    eprintln!("Shutdown edit {edit} · {} {:?}", node.name, next.run.stats(node));
                }
            }
            for node in [
                &next.plan.print.node,
                &next.plan.gcode.node,
                &next
                    .plan
                    .composition
                    .as_ref()
                    .unwrap()
                    .viewer
                    .as_ref()
                    .unwrap()
                    .node,
                &replay.parse.node,
                &replay.replay.node,
                &replay.flow.node,
                &replay.travel.as_ref().ok_or("Missing X1C travel audit")?.node,
                &replay.x1c.as_ref().ok_or("Missing X1C procedure audit")?.node,
                &replay
                    .controller
                    .as_ref()
                    .ok_or("Missing X1C controller audit")?
                    .node,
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
    // Opt-in diagnostic, marked as not printable in its first line.
    if let Some(path) = env::var_os("SLICER_COMPARE_LISTING") {
        fs::write(path, report.gcode.as_str()).map_err(|e| format!("Listing: {e}"))?;
    }
    let mut ours = model(report.gcode.as_str(), Some(&report), &draw)?;
    if let Some(g) = &report.plan.branches[0].gap_fill {
        let mut detail = Vec::new();
        for &layer in &draw {
            let Some(i) = layer.checked_sub(1).map(slicer::LayerId) else {
                continue;
            };
            let Some(areas) = report.run.layer_output(&g.areas, i) else {
                continue;
            };
            let paths = report
                .run
                .layer_output(&g.paths, i)
                .ok_or("Missing gap paths")?;
            detail.push(json!({"layer":layer, "gaps_um":areas.gaps,"thin_um":areas.thin,
                "paths":paths.geometry.paths.iter().map(|p|json!({"thin":p.fill == Fill::ThinWall,"points_um":p.points,"widths_um":p.widths_um})).collect::<Vec<_>>()}));
        }
        ours["classic_layers"] = json!(detail);
    }
    ours["support_checks"] = support_checks(&report)?;
    ours["wall_resolution"] = wall_error(&report)?;
    ours["aligned_seams"] = aligned_seams(&report)?;
    ours["routing"] = routing(&report)?;
    ours["bridge_checks"] = bridge_checks(&report)?;
    let landings = landing_checks(&report);
    let validation = report
        .run
        .output(&report.plan.landings)
        .ok_or("Missing landing audit")?;
    if landings["lines"] != validation.checked
        || landings["without_contact"] != validation.unsupported_moves.len()
        || landings["unsupported_starts"] != validation.unsupported_starts
        || landings["unsupported_ends"] != validation.unsupported_ends
    {
        return Err("Bridge endpoints disagree with independent path check".into());
    }
    ours["bridge_landings"] = landings;
    ours["settings"] = json!({
        "printer": id.name.as_ref(),
        "process": job.process.name.as_ref(),
        "material": job.materials[0].name.as_ref(),
        "bed": format!("{:?}",resolved.bed_surface),
        "walls": o.strength.walls,
        "seam_position": format!("{:?}",o.planning.seam),
        "seam_placement_away_from_overhangs": o.planning.seam_placement_away_from_overhangs,
        "seam_gap_um": o.planning.seam_gap_um,
        "bead_shape": format!("{:?}",o.planning.bead_shape),
        "bridges": o.planning.bridges.enabled,
        "vertical_shell":o.planning.vertical_shell.as_str(),
        "detect_floating_vertical_shell":o.planning.detect_floating_vertical_shell,
        "classic":o.planning.classic.is_some(),
        "detect_thin_wall":o.planning.classic.is_some_and(|s|s.detect_thin_wall),
        "filter_out_gap_fill_um":o.planning.classic.map(|s|s.filter_out_gap_fill_um),
        "gap_infill_speed":o.planning.machine.speed.gap_mm_s.mm_s(),
        "detect_narrow_internal_solid_infill":o.planning.detect_narrow_internal_solid_infill,
        "vertical_shell_speed":o.planning.machine.speed.vertical_shell.to_string(),
        "reduce_infill_retraction":o.planning.reduce_infill_retraction,
        "retract_when_changing_layer":o.planning.machine.retraction.on_layer_change,
        "bridge_angle": o.planning.bridges.angle_degrees,
        "bridge_flow": o.planning.bridges.flow_permille,
        "thick_bridges": o.planning.bridges.thick_external,
        "bridge_mm_s": o.planning.machine.speed.bridge_mm_s.mm_s(),
        "overhang_wall_mm_s": o.planning.machine.speed.overhang_wall_mm_s.map(slicer::Speed::mm_s),
        "overhang_bands_mm_s": o.planning.machine.speed.overhang_bands_mm_s.map(slicer::Speed::mm_s),
        "wall_mm_s": o.planning.machine.speed.wall_mm_s.mm_s(),
        "plane_side": format!("{:?}",o.planning.plane_side),
        "elephant_foot_um": o.planning.elephant_foot_um,
        "infill_overlap_percent": o.planning.infill_overlap_percent,
        "routing": format!("{:?}", o.planning.routing),
        "wall_resolution_um": o.planning.wall_resolution.max_deviation_um,
        "first_layer_mm_s": o.planning.machine.speed.first_layer_mm_s.map(slicer::Speed::mm_s),
        "first_fill_mm_s": o.planning.machine.speed.first_fill_mm_s.map(slicer::Speed::mm_s),
        "inner_wall_mm_s": profiles::OptionKey::InnerWallSpeed.get(&o),
        "sparse_percent": o.strength.density.percent(),
        "sparse_pattern": "alternating rectilinear",
        "max_infill_turn_um": o.strength.infill_connections.limit_um(),
        "top_layers": o.strength.top_layers,
        "bottom_layers": o.strength.bottom_layers,
        "layer_height": o.slice.layer_height,
    });
    ours["settings"]["skin_mm_s"] = json!(o.planning.machine.speed.skin_mm_s.mm_s());
    ours["settings"]["section_xy"] = json!(format!("{:?}", o.planning.section_xy));
    ours["settings"]["section_z"] = json!(format!("{:?}", o.planning.section_z));
    ours["settings"]["loop_direction"] = json!(format!("{:?}", o.planning.loop_direction));
    ours["settings"]["detect_overhang_wall"] =
        json!(o.planning.classic.map(|s| s.detect_overhang_wall));
    ours["settings"]["slice_closing_radius_um"] = json!(o.planning.slice_closing_radius_um);
    ours["settings"]["monotonic_sub_top"] =
        json!(o.planning.surfaces.is_some_and(|p| p.monotonic_sub_top));
    ours["settings"]["monotonic_bottom"] =
        json!(o.planning.surfaces.is_some_and(|p| p.monotonic_bottom));
    ours["settings"]["monotonic_top_lines"] =
        json!(o.planning.surfaces.is_some_and(|p| p.top_pattern == slicer::TopPattern::MonotonicLines));
    ours["settings"]["minimum_sparse_infill_area_mm2"] = json!(
        o.planning
            .surfaces
            .map(|p| p.minimum_sparse_area_milli_mm2 as f64 / 1000.)
    );
    if let Some(classic) = o.planning.classic {
        let settings = &mut ours["settings"];
        settings["top_one_wall_type"] = json!(classic.top_one_wall.as_str());
        settings["top_area_threshold_percent"] = json!(classic.top_area_threshold_percent);
        settings["only_one_wall_first_layer"] = json!(classic.only_one_wall_first_layer);
    }

    ours["estimated_seconds"] = json!(report.run.value.seconds());
    ours["cooling"] = json!({
        "floor_policy":format!("{:?}",o.planning.job.slowdown.at_floor),
        "target_ms":o.planning.job.slowdown.min_layer_ms,
        "floor_mm_s":o.planning.job.slowdown.min_print_mm_s.map(slicer::Speed::mm_s),
        "dwell_ms":report.layer_times.iter().map(|l|u64::from(l.dwell_ms)).sum::<u64>(),
        "below_target":report.cooling.controls.iter().filter(|c|c.shortfall_ms>0).map(|c|json!({
            "layer":c.run.layer.0+1,"shortfall_ms":c.shortfall_ms
        })).collect::<Vec<_>>(),
    });
    ours["planned_filament_mm"] = json!(report.run.value.filament_mm);
    let clips: usize = report.layers.iter().map(|layer| layer.infill).sum();
    let chains: usize = report
        .plate
        .objects
        .iter()
        .flat_map(|part| part.connected_infill.iter())
        .map(|layer| layer.chains.len())
        .sum();
    let turns: usize = report
        .plate
        .objects
        .iter()
        .flat_map(|part| part.connected_infill.iter())
        .map(|layer| layer.turns)
        .sum();
    ours["infill_connections"] = json!({
        "clipped_strokes": clips, "chains": chains, "turns": turns
    });
    if let Some(fits) = check_sparse_fit(&report)? {
        ours["infill_connections"]["fit"] = fits;
    }
    let mut limits = Vec::new();
    if let Some(changes) = report.run.output(&report.plan.overhangs) {
        let mut deposits = 0;
        let mut changes = changes.iter().peekable();
        for (i, d) in report.machine.extrusion.deposits.iter().enumerate() {
            if let Some(w) = changes.next_if(|w| w.index == i) {
                let band = match w.band {
                    slicer::WallBand::Unsupported => json!("free"),
                    slicer::WallBand::Span => json!("span"),
                    slicer::WallBand::Partial(degree) => json!(degree),
                };
                limits.push(json!([deposits, band, report.machine.speed[i].requested_mm_s]));
            }
            deposits += usize::from(d.volume_mm3 > 0.);
        }
    }
    ours["wall_limits"] = json!(limits);
    ours["retraction_checks"] = retraction_checks(&report)?;
    ours["planned_moves"] = json!(report.machine.print.moves.len());
    ours["replay_unknown_effects"] = json!(checks.unknowns());
    ours["replay_checked_commands"] = json!(checks.checked_commands);
    ours["replay_errors"] = json!(checks.errors());
    if let Some(t) = report.transfer_audit() {
        ours["travel_checks"] = json!({
            "gaps":t.gaps, "pairs":t.pairs, "wipes":t.wipes, "loop_wipes":t.loop_wipes,
            "normal":t.normal, "slopes":t.slopes, "spirals":t.spirals,
            "errors": t.issues.iter().map(|i|i.count).sum::<usize>(),
        });
    }
    let audit = report.flow_audit().unwrap();
    ours["physical_checks"] = json!({
        "moves": audit.moves, "deposits": audit.deposits, "overhang_walls": audit.overhang_walls,
        "max_cumulative_e_error_nm": audit.max_error_pm as f64 / 1000.,
        "nominal_peak_mm3_s": audit.peak_flow_micros as f64 / 1e6,
        "encoded_peak_mm3_s": audit.peak_encoded_flow_micros as f64 / 1e6,
        "flow_limit_mm3_s": o.planning.machine.speed.max_flow_mm3_s(),
        "machine_warnings": report.machine.validation.warnings.len(),
        "errors": audit.issues.iter().map(|i| i.count).sum::<usize>(),
    });
    let external = fs::read_to_string(reference).map_err(|e| e.to_string())?;
    ours["procedures"] = procedure_comparison(&report, &external)?;
    let ctrl = report.controller_audit().ok_or("Missing X1C controller audit")?;
    ours["controller_checks"] = json!({"setup":ctrl.setup_commands,"moves":ctrl.moves,"changes":ctrl.transitions,"errors":ctrl.issues.iter().map(|i|i.count).sum::<usize>()});
    let x1c = report.x1c_audit().ok_or("Missing X1C procedure audit")?;
    ours["procedure_checks"] = json!({
        "startup_cases": x1c.startup_cases, "shutdown_cases": x1c.shutdown_cases,
        "layer_notifications": x1c.layers, "errors": x1c.issues.iter().map(|i| i.count).sum::<usize>(),
    });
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
                "; wall_generator =",
                "; gap_infill_speed =",
                "; filter_out_gap_fill =",
                "; detect_thin_wall =",
                "; seam_position =",
                "; seam_placement_away_from_overhangs =",
                "; seam_gap =",
                "; z_hop_types =",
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
    let tags = report.x1c_viewer_tags().ok_or("Missing X1C layer metadata")?;
    // A missing physical layer can shift every subsequent viewer
    // ordinal. Report the failed preview gate before comparing those
    // ordinals. Keep both checks ahead of any write.
    let inspection = env::var_os("SLICER_COMPARE_PREVIEW")
        .map(|name| report.checked_x1c_preview().map(|text| (name, text)))
        .transpose()?;
    let by_comments = model(report.gcode.as_str(), None, &[])?;
    for key in [
        "deposition",
        "travel",
        "gaps",
        "layers",
        "retractions",
        "endpoint_bounds_mm",
        "deposition_fan_pwm",
    ] {
        if by_comments[key] != ours[key] {
            return Err(format!("G-code comments disagree with the source map for {key}"));
        }
    }
    ours["viewer"] = json!({
        "layers": tags.layers,
        "features": tags.features,
        "widths": tags.widths,
        "max_z_mm": tags.max_z_um as f64 / 1000.,
        "by_comments": by_comments["features"],
        "transfers_by_feature": by_comments["transfers_by_feature"],
        "runs_by_start_feature":by_comments["runs_by_start_feature"],
    });
    let mut result = json!({"ours":ours,"bambu":reference});
    if env::var_os("SLICER_COMPARE_GEOMETRY").is_some() {
        result["geometry"] = geometry::compare(
            &s, report.gcode.as_str().to_owned(), external, &draw, &by_comments, &reference,
        )?;
    }
    if let Some((name, text)) = inspection {
        let file = preview(text, &name.to_string_lossy())?;
        eprintln!("Inspection only · {} · do not print", file.display());
    }
    println!("{result}");
    Ok(())
}

#[test]
fn inspection_copies_require_a_plain_name_and_never_overwrite_an_existing_file() {
    for name in ["", ".", "..", "job.gcode", "../elsewhere", "/tmp/file", "a\\b"] {
        assert!(preview("test", name).unwrap_err().contains("preview name"));
    }
    let name = format!("test-{}", std::process::id());
    let path = preview("first", &name).unwrap();
    assert_eq!(
        path.file_name().unwrap().to_str().unwrap(),
        format!("{name}.preview.gcode")
    );
    assert!(preview("replacement", &name).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "first");
    assert!(!path.with_extension("partial").exists());
    fs::remove_file(path).unwrap();
}

#[test]
fn runs_keep_continuous_turns_and_separate_sub_millimetre_gaps() {
    let m = model(
        "G1 X0 Y0 Z0.2\nM83\n; CHANGE_LAYER\n; FEATURE: Internal solid infill\nG1 X8 E1\nG1 Y0.4 E0.05\nG1 X0 E1\nG1 Y0.8\nG1 X8 E1\nG1 X9\nG1 X10 E0.1",
        None, &[],
    ).unwrap();
    assert_eq!(m["runs_by_start_feature"]["Internal solid infill"], 3);
    assert_eq!(m["gaps"]["all"]["count"], 2);
    assert_eq!(m["gaps"]["under_1_mm"]["count"], 1);
    assert_eq!(m["gaps"]["under_1_mm"]["travel_mm"], 0.4);
}

#[test]
fn reference_excludes_procedures_and_combines_split_wipe_retractions() {
    let source = "G1 X0 Y0 Z0\nM83\nG1 X20 E2\n; CHANGE_LAYER\n; FEATURE: Inner wall\nG1 X30\nG1 X31 E1 F3000\nG1 E-0.1\nG1 X32 E-0.2\nG1 X33\nG1 E0.3\nG3 X34 Y1 I0 J1 E0.5\nG1 E-1\n; FEATURE: Custom\nG1 X0 Y0 E4";
    let m = model(source, None, &[1]).unwrap();
    assert_eq!(m["retractions"], 1);
    let incoming = &m["gaps"]["by_destination_layer"]["1"];
    assert_eq!(incoming["travel_mm"], 2.);
    assert_eq!(incoming["retractions"], 1);
    assert_eq!(m["first_layer_feed_range_mm_s"]["Inner wall"], json!([50., 50.]));
    assert_eq!(m["travel"]["path_mm"], 2.);
    assert_eq!(m["gaps"]["wall_to_wall"]["xy_mm"], 2.);
    assert_eq!(m["gaps"]["all"]["wipe_mm"], 1.);
    assert_eq!(m["gaps"]["all"]["departure_shift_mm"], -1.);
    assert_eq!(m["gaps"]["all"]["remaining_detour_mm"], 0.);
    assert_eq!(m["gaps"]["all"]["count"], 1);
    assert_eq!(m["deposition"]["filament_mm"], 1.5);
    assert_eq!(m["deposition"]["arcs"], 1);
    assert_eq!(m["paths_xy"]["1"]["Inner wall"].as_array().unwrap().len(), 2);
}

#[test]
fn gaps_count_helical_and_segmented_lifts_separately_from_wipes_and_vertical_hops() {
    let m = model(
        "G1 X0 Y0 Z0.2
M83
; CHANGE_LAYER
; FEATURE: Inner wall
G1 X1 E1
G1 X0 E-0.8
G3 Z0.6 I1 J0 P1
G1 X4 Y4
G1 Z0.2
; FEATURE: Outer wall
G1 X5 E1
G1 X6 Z0.3
G1 Y5 Z0.4
G1 X5 Z0.5
G1 Y4 Z0.6
; CHANGE_LAYER
G1 X20
G1 Z0.4
G1 X21 E1
G1 Z0.8
G1 X24
G1 Z0.4
; FEATURE: Sparse infill
G1 X25 E1
G1 X100",
        None,
        &[],
    )
    .unwrap();
    let g = &m["gaps"];
    let by_feature = &m["transfers_by_feature"];
    assert_eq!(by_feature["Inner wall → Outer wall"]["xy_mm"], 5.);
    assert_eq!(by_feature["Layer change"]["xy_mm"], 15.);
    assert_eq!(by_feature["Outer wall → Sparse infill"]["xy_mm"], 3.);
    let total: f64 = by_feature
        .as_object()
        .unwrap()
        .values()
        .map(|g| g["travel_mm"].as_f64().unwrap())
        .sum();
    assert!((total - m["travel"]["path_mm"].as_f64().unwrap()).abs() < 1e-8);
    assert_eq!(g["all"]["count"], 3);
    assert_eq!(g["all"]["xy_mm"], 23.);
    assert_eq!(g["all"]["wipe_mm"], 1.);
    assert!(
        (g["all"]["departure_shift_mm"].as_f64().unwrap() - (4_f64.hypot(4.) - 5.)).abs() < 1e-8
    );
    assert!((g["all"]["vertical_mm"].as_f64().unwrap() - 1.4).abs() < 1e-8);
    let overhead = std::f64::consts::TAU.hypot(0.4) + 4. * 1_f64.hypot(0.1);
    assert!((g["all"]["remaining_detour_mm"].as_f64().unwrap() - overhead).abs() < 1e-8);
    assert_eq!(g["all"]["over_10_mm"], 1);
    assert_eq!(g["all"]["spirals"], 2);
    assert_eq!(g["wall_to_wall"]["xy_mm"], 5.);
    assert_eq!(g["wall_to_wall"]["spirals"], 1);
    assert_eq!(g["layer_changes"]["xy_mm"], 15.);
    assert_eq!(g["wall_to_wall_xy_mm_by_layer"], json!({"1": 5.}));
    assert_eq!(g["incoming_xy_mm_by_layer"], json!({"2": 15.}));
    assert_eq!(g["layer_changes"]["spirals"], 1);
    let arrivals = &g["by_destination_layer"];
    assert_eq!(arrivals["1"]["count"], 1);
    assert_eq!(arrivals["1"]["xy_mm"], 5.);
    assert_eq!(arrivals["1"]["retractions"], 1);
    assert_eq!(arrivals["2"]["count"], 2);
    assert_eq!(arrivals["2"]["xy_mm"], 18.);
    assert_eq!(arrivals["2"]["retractions"], 0);
    assert_eq!(arrivals["2"]["spirals"], 1);
    let incoming = 4. * 1_f64.hypot(0.1) + 15. + 0.2 + 3. + 0.8;
    assert!((arrivals["2"]["travel_mm"].as_f64().unwrap() - incoming).abs() < 1e-8);
    assert_eq!(g["all"]["travel_mm"], m["travel"]["path_mm"]);
}
