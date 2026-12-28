// SPDX-License-Identifier: AGPL-3.0-only
//! Runs each algorithm on the state that Studio had and compares the results with Studio's
//! own. Reads a dump of `target/studio-oracle` from stdin:
//! `zstd -dc dumps/benchy.jsonl.zst | parity benchy [step...]`
//! `HEIGHT` is that of the model in millimetres, `PART` its STL file and `GCODE` the listing
//! that `corpus.py dumps` wrote next to the dump. `VERTICAL_SHELL` is `partial` or `disabled` if
//! Studio had that in place of `enabled`, and `DETECT_FLOATING` is `0` if it did not detect
//! floating vertical shells.
//! Prints one line for each step: layers, how many differ and the first that does.
use clipper6::{ExPolygon, ExPolygons, Point, Polygon, Polyline};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::BufRead;
use studio::extrusion::{Collection, Entity, Loop, Path, Role};
use studio::fill::group::{Choice, Flows};
use studio::fill::{self, Below, Group, Pattern, Phase};
use studio::horizontal_shells::{Crossing, Spread};
use studio::infill_bridges::{self, Bridge};
use studio::cooling::{self, Editor};
use studio::motion::{self, Inside, Instance, Overhangs, Printer, State};
use studio::order::{self, Head, Loops, Part};
use studio::seam::{self, Candidate, LayerSeams, Outline, Point3, Position, Seams, Visibility, Wall};
use studio::speed::{Speeds, WallSpeeds};
use studio::surfaces::{self, Kind, Shell, Surface};
use studio::{Flow, arcs, brim, elephant_foot, external, scale, slices, walls};

type Records = BTreeMap<(String, String), BTreeMap<i64, Vec<Value>>>;

struct Dump(Records);

impl Dump {
    fn read() -> Self {
        let mut records = Records::new();
        for line in std::io::stdin().lock().lines() {
            let mut record: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let key = |k: &str| record[k].as_str().unwrap().to_owned();
            let layers = records.entry((key("step"), key("type"))).or_default();
            let layer = record["layer"].as_i64().unwrap();
            layers.entry(layer).or_default().push(record["data"].take());
        }
        Self(records)
    }

    fn layers(&self, step: &str, kind: &str) -> impl Iterator<Item = (i64, &Value)> {
        let layers = self.0.get(&(step.to_owned(), kind.to_owned()));
        layers.into_iter().flatten().map(|(&layer, records)| (layer, &records[0]))
    }

    fn at(&self, step: &str, kind: &str, layer: i64) -> Option<&Value> {
        self.layers(step, kind).find(|&(l, _)| l == layer).map(|(_, value)| value)
    }
}

fn polygon(value: &Value) -> Polygon {
    let coordinate = |v: &Value| i32::try_from(v.as_i64().unwrap()).unwrap();
    let points = value.as_array().unwrap().iter();
    points.map(|p| Point { x: coordinate(&p[0]), y: coordinate(&p[1]) }).collect::<Vec<_>>().into()
}

fn expolygon(value: &Value) -> ExPolygon {
    let mut rings = value.as_array().unwrap().iter().map(polygon);
    ExPolygon { contour: rings.next().unwrap(), holes: rings.collect() }
}

fn expolygons(value: &Value) -> ExPolygons {
    value.as_array().unwrap().iter().map(expolygon).collect()
}

fn surfaces(value: &Value) -> ExPolygons {
    value.as_array().unwrap().iter().map(|s| expolygon(&s["expolygon"])).collect()
}

fn kind(value: &Value) -> Kind {
    match value.as_str().unwrap() {
        "stTop" => Kind::Top,
        "stBottom" => Kind::Bottom,
        "stBottomBridge" => Kind::BottomBridge,
        "stInternal" => Kind::Internal,
        "stFloatingVerticalShell" => Kind::FloatingVerticalShell,
        "stInternalSolid" => Kind::InternalSolid,
        "stSubTop" => Kind::SubTop,
        "stInternalBridge" => Kind::InternalBridge,
        "stInternalVoid" => Kind::InternalVoid,
        "stPerimeter" => Kind::Perimeter,
        kind => panic!("surface {kind}"),
    }
}

/// Surfaces with their types. No fixture uses the fields that `Surface` lacks.
fn typed(value: &Value) -> Vec<Surface> {
    let surface = |s: &Value| {
        let kind = kind(&s["surface_type"]);
        let number = |k: &str| s[k].as_f64().unwrap();
        let rest = ["thickness", "thickness_layers", "extra_perimeters"].map(number);
        assert_eq!(rest, [-1., 1., 0.]);
        Surface { kind, expolygon: expolygon(&s["expolygon"]), bridge_angle: number("bridge_angle") }
    };
    value.as_array().unwrap().iter().map(surface).collect()
}

fn role(value: &Value) -> Role {
    match value.as_str().unwrap() {
        "erPerimeter" => Role::Perimeter,
        "erExternalPerimeter" => Role::ExternalPerimeter,
        "erOverhangPerimeter" => Role::OverhangPerimeter,
        "erGapFill" => Role::GapFill,
        "erInternalInfill" => Role::InternalInfill,
        "erSolidInfill" => Role::SolidInfill,
        "erFloatingVerticalShell" => Role::FloatingVerticalShell,
        "erTopSolidInfill" => Role::TopSolidInfill,
        "erBottomSurface" => Role::BottomSurface,
        "erBridgeInfill" => Role::BridgeInfill,
        "erBrim" => Role::Brim,
        role => panic!("role {role}"),
    }
}

fn path(value: &Value) -> Path {
    let number = |k: &str| value[k].as_f64().unwrap();
    let line = Polyline::from(polygon(&value["points"]).points);
    let (width, height) = (number("width") as f32, number("height") as f32);
    let path = Path::new(role(&value["role"]), line, number("mm3_per_mm"), width, height);
    let fitting = value["fitting"].as_array().unwrap().iter().map(fit).collect();
    let no_extrusion = value["no_extrusion"].as_bool().unwrap();
    let floating = value["customize_flag"].as_u64().unwrap() == 2;
    let (overhang_degree, smooth_speed) = (number("overhang_degree"), number("smooth_speed"));
    // The dump does not say it: only bridges over infill are as high as the nozzle is wide.
    let over_infill = path.role == Role::BridgeInfill && height == NOZZLE;
    Path { overhang_degree, no_extrusion, floating, over_infill, smooth_speed, fitting, ..path }
}

fn fit(value: &Value) -> arcs::Fit {
    let index = |k: &str| value[k].as_u64().unwrap() as usize;
    let arc = &value["arc"];
    let number = |k: &str| arc[k].as_f64().unwrap();
    let point = |k: &str| polygon(&serde_json::json!([arc[k]])).points[0];
    let kind = value["type"].as_str().unwrap();
    let arc = (kind != "Linear_move").then(|| arcs::Arc {
        center: point("center"),
        radius: number("radius"),
        length: number("length"),
        angle: number("angle"),
        polar_start: number("polar_start"),
        polar_end: number("polar_end"),
        start: point("start_point"),
        end: point("end_point"),
        ccw: kind == "Arc_move_ccw",
    });
    arcs::Fit { start: index("start"), end: index("end"), arc }
}

fn entity(value: &Value) -> Entity {
    let list = |k: &str| value[k].as_array().unwrap().iter();
    match value["kind"].as_str().unwrap() {
        "path" => Entity::Path(path(value)),
        "multipath" => Entity::Multi(list("paths").map(path).collect()),
        "loop" => {
            let role = value["loop_role"].as_u64().unwrap() as u8;
            Entity::Loop(Loop { paths: list("paths").map(path).collect(), role })
        }
        "collection" => Entity::Collection(Collection {
            entities: list("entities").map(entity).collect(),
            no_sort: value["no_sort"].as_bool().unwrap(),
        }),
        kind => panic!("kind {kind}"),
    }
}

fn entities(value: &Value) -> Vec<Entity> {
    value["entities"].as_array().unwrap_or_else(|| value.as_array().unwrap()).iter().map(entity).collect()
}

/// The settings of every fixture.
const WALLS: walls::Settings = walls::Settings {
    walls: 2,
    detect_overhangs: true,
    overhang_speeds: true,
    gap_fill: true,
    sparse_infill: true,
    resolution: 0.012,
    arcs: true,
};

const INSIDE: walls::InsideSettings =
    walls::InsideSettings { infill_overlap: 15., sparse_width: 0.45, resolution: 0.012 };

/// Each path on one line.
fn describe(entities: &[Entity], at: &str, out: &mut Vec<String>) {
    let path = |p: &Path| {
        let points: Vec<_> = p.polyline.points.iter().map(|p| (p.x, p.y)).collect();
        let Path { role, width, height, mm3_per_mm, overhang_degree, floating, fitting, .. } = p;
        let (speed, flags) = (p.smooth_speed, [p.no_extrusion, p.over_infill, p.can_reverse]);
        format!("{role:?} {floating} {width} {height} {mm3_per_mm} {overhang_degree} {speed} {flags:?} {points:?} {fitting:?}")
    };
    for (i, entity) in entities.iter().enumerate() {
        match entity {
            Entity::Path(p) => out.push(format!("{at}{i} {}", path(p))),
            Entity::Multi(paths) => {
                let line = |(j, p)| format!("{at}{i}/{j} multi {}", path(p));
                out.extend(paths.iter().enumerate().map(line));
            }
            Entity::Loop(l) => {
                let line = |(j, p)| format!("{at}{i}/{j} loop {} {}", l.role, path(p));
                out.extend(l.paths.iter().enumerate().map(line));
            }
            Entity::Collection(c) => describe(&c.entities, &format!("{at}{i}."), out),
        }
    }
}

/// With `SHOW=1`: the first path that differs, to stderr.
fn show_difference(what: &str, ours: &[Entity], theirs: &[Entity]) {
    if ours == theirs || std::env::var_os("SHOW").is_none() {
        return;
    }
    let lines = [ours, theirs].map(|entities| {
        let mut out = Vec::new();
        describe(entities, "", &mut out);
        out
    });
    let [a, b] = &lines;
    let i = a.iter().zip(b).position(|(a, b)| a != b).unwrap_or(a.len().min(b.len()));
    let cut = |l: &[String]| l.get(i).map_or(String::new(), |s| s.chars().take(700).collect());
    eprintln!("{what}: {} paths, Studio {}, first {i}\n  {}\n  {}", a.len(), b.len(), cut(a), cut(b));
}

/// Classic walls of every layer, one row for each kind of result.
fn check_walls(dump: &Dump, report: &mut Report) {
    let islands: BTreeMap<_, _> =
        dump.layers("lslices", "expolygons").map(|(l, v)| (l, expolygons(v))).collect();
    let mut rows = Vec::new();
    for (layer, value) in dump.layers("perimeters", "slices") {
        let slices = surfaces(value);
        let height = dump.at("layers", "layer", layer).unwrap()["height"].as_f64().unwrap() as f32;
        let flow = |width| Flow::new(width, height, NOZZLE);
        let first = layer == 0;
        let width = |w| flow(if first { 0.5 } else { w });
        let flows = walls::Flows { external: width(0.42), inner: width(0.45) };
        let near = |l| islands.get(&l).map(Vec::as_slice);
        let (lower, upper) = (near(layer - 1), near(layer + 1));
        let external = walls::external(&slices, width(0.42), None, WALLS.resolution, WALLS.arcs);
        let tops = upper.map(|upper| walls::open_tops(&external, upper, [0.42, 0.45].map(width), 200.));
        // Nothing covers the last layer.
        let single = tops.as_ref().map_or(walls::SingleWall::Everywhere, walls::SingleWall::Open);
        let ours = walls::classic(&external, walls::Layer { lower, single, flows }, &WALLS);
        let inside = walls::inside(&ours.rooms, &[], [0.42, 0.45, 0.42].map(width), &INSIDE);
        let theirs = |kind| dump.at("perimeters", kind, layer).unwrap();
        let loops: Vec<_> = ours.loops.into_iter().map(Entity::Collection).collect();
        let their_loops = entities(theirs("perimeters"));
        show_difference(&format!("{} walls {layer}", report.case), &loops, &their_loops);
        let their_gaps = entities(theirs("thin_fills"));
        show_difference(&format!("{} gaps {layer}", report.case), &inside.gap_fill, &their_gaps);
        rows.push((layer, [
            loops == their_loops,
            inside.gap_fill == their_gaps,
            inside.fill == surfaces(theirs("fill_surfaces")),
            inside.fill_no_overlap == expolygons(theirs("fill_no_overlap")),
        ]));
    }
    for (i, step) in ["walls", "gap_fill", "fill", "no_overlap"].into_iter().enumerate() {
        rows.iter().for_each(|(layer, same)| report.check(step, *layer, same[i]));
    }
}

/// With `SHOW=1`: how two lists of surfaces differ, to stderr.
fn show_surfaces(what: &str, ours: &[Surface], theirs: &[Surface]) {
    if ours == theirs || std::env::var_os("SHOW").is_none() {
        return;
    }
    let kinds = |s: &[Surface]| s.iter().map(|s| s.kind).collect::<Vec<_>>();
    let same = ours.iter().zip(theirs).take_while(|(a, b)| a == b).count();
    let cut = |s: &[Surface]| format!("{:?}", s.get(same)).chars().take(900).collect::<String>();
    eprintln!("{what}: {:?}\n  Studio {:?}\n  first {same}", kinds(ours), kinds(theirs));
    eprintln!("  {}\n  {}", cut(ours), cut(theirs));
}

/// Those at the top and at the bottom.
const SHELLS: [surfaces::ShellSettings; 2] = [
    surfaces::ShellSettings { layers: 5, thickness: 1. },
    surfaces::ShellSettings { layers: 3, thickness: 0. },
];

/// `ensure_vertical_shell_thickness` of the dump.
fn vertical_shell() -> String {
    std::env::var("VERTICAL_SHELL").unwrap_or_else(|_| "enabled".into())
}

/// All bottoms from the lowest layer up, and then all tops from the last one down.
fn horizontal_shells(
    slices: &[Vec<Surface>],
    mut surfaces: Vec<Vec<Surface>>,
    zs: &[[f64; 2]],
    flow: impl Fn(usize, f32) -> Flow,
) -> Vec<Vec<Surface>> {
    let count = surfaces.len();
    let own = |i: usize, surfaces: &[Vec<Surface>], kinds: &[Kind], left: Option<usize>| -> Vec<_> {
        let left = left.unwrap_or(0);
        let spread = |&kind| Spread::new(kind, &slices[i], &surfaces[i], flow(i, 0.42), false);
        kinds.iter().filter_map(spread).map(|spread| (spread, left)).collect()
    };
    let cross = |surfaces: &mut Vec<Surface>, i: usize, shells: Vec<(Spread, usize)>| -> Vec<_> {
        let next = |(spread, left): (Spread, usize)| {
            let left = left.checked_sub(1)?;
            match spread.cross(surfaces, flow(i, 0.42)) {
                Crossing::Ended => None,
                Crossing::Same => Some((spread, left)),
                Crossing::Less(spread) => Some((spread, left)),
            }
        };
        shells.into_iter().filter_map(next).collect()
    };
    let bottom = |i: usize| zs[i][0] - zs[i][1];
    let mut shells = Vec::new();
    for i in 0..count {
        shells = cross(&mut surfaces[i], i, shells);
        let reach = SHELLS[1].reach((i + 1..count).map(|n| bottom(n) - bottom(i)));
        shells.extend(own(i, &surfaces, &[Kind::Bottom, Kind::BottomBridge], reach));
    }
    shells.clear();
    for i in (0..count).rev() {
        let reach = SHELLS[0].reach((0..i).rev().map(|n| zs[i][0] - zs[n][0]));
        let mut next = own(i, &surfaces, &[Kind::Top], reach);
        next.extend(cross(&mut surfaces[i], i, shells));
        shells = next;
    }
    surfaces
}

fn bridge_over_infill(layers: &[infill_bridges::Layer], zs: &[[f64; 2]]) -> Vec<Vec<Surface>> {
    let thick = Flow::bridging(NOZZLE, NOZZLE);
    let mut bridges: Vec<Option<Vec<Bridge>>> = vec![None];
    for pair in layers.windows(2) {
        let found = infill_bridges::candidates(&pair[1], &pair[0]);
        bridges.push((!found.is_empty()).then_some(found));
    }
    let with = bridges.iter().enumerate().filter_map(|(i, b)| Some((i, b.as_ref()?)));
    let with: Vec<_> = with.map(|(i, b)| (i, layers[i].print_z, b.as_slice())).collect();
    for cluster in infill_bridges::clusters(&with, thick) {
        for (at, &i) in cluster.iter().enumerate() {
            let lower = i.checked_sub(2).map(|l| layers[l].surfaces);
            let flows = fill_flows(i - 1, zs[i - 1][1] as f32);
            let lines = infill_bridges::sparse_lines(
                layers[i - 1].surfaces,
                lower,
                &flows,
                &FILLS,
                &phase(i - 1),
            );
            let own = bridges[i].take().unwrap();
            let done = cluster[..at].iter().rev();
            let done: Vec<_> =
                done.map(|&l| (layers[l].print_z, bridges[l].as_deref().unwrap())).collect();
            let zs = layers[..i].iter().rev().map(|l| l.print_z);
            let depth = infill_bridges::depth(layers[i].print_z, zs, thick);
            let below = layers[i - depth..i].iter().rev();
            let expanded =
                infill_bridges::expand_bridges(&layers[i], own, below, &done, &lines, thick);
            bridges[i] = Some(expanded);
        }
    }
    let apply = |(i, layer): (usize, &infill_bridges::Layer)| {
        let above = bridges.get(i + 1).and_then(Option::as_deref);
        let above = above.map(|b| (b, layers[i + 1].solid));
        infill_bridges::apply(layer, bridges[i].as_deref(), above)
    };
    layers.iter().enumerate().map(apply).collect()
}

/// Each step from the fill surfaces that Studio had before it.
fn check_surfaces(dump: &Dump, report: &mut Report) {
    let by_layer = |step, kind| dump.layers(step, kind).map(|(_, value)| value);
    let islands: Vec<_> = by_layer("lslices", "expolygons").map(expolygons).collect();
    let fills: Vec<_> = by_layer("perimeters", "fill_expolygons").map(expolygons).collect();
    let count = islands.len();
    let zs: Vec<_> = by_layer("layers", "layer")
        .map(|l| ["print_z", "height"].map(|k| l[k].as_f64().unwrap()))
        .collect();
    let flow = |layer: usize, width| {
        Flow::new(if layer == 0 { 0.5 } else { width }, zs[layer][1] as f32, NOZZLE)
    };
    let steps = |name| -> Vec<Vec<Surface>> { by_layer(name, "fill_surfaces").map(typed).collect() };
    let check = |report: &mut Report, step, layer: usize, ours: &[Surface], theirs: &[Surface]| {
        show_surfaces(&format!("{} {step} {layer}", report.case), ours, theirs);
        report.check(step, layer as i64, ours == theirs);
    };
    let detected = steps("detect_surfaces_type");
    let slices: Vec<_> = by_layer("detect_surfaces_type", "slices").map(typed).collect();
    if report.wants("detect_surfaces_type") {
        for (i, value) in by_layer("perimeters", "slices").enumerate() {
            let near = |l: Option<usize>| Some(islands.get(l?)?.as_slice());
            let ours = surfaces::classify(
                &surfaces(value),
                near(i.checked_sub(1)),
                near(Some(i + 1)),
                flow(i, 0.42),
                [true, true],
            );
            check(report, "detect_surfaces_type", i, &ours, &slices[i]);
        }
        for i in 0..count {
            check(report, "clip", i, &surfaces::clip(&slices[i], &fills[i]), &detected[i]);
        }
    }
    let prepared = steps("prepare_fill_surfaces");
    if report.wants("prepare_fill_surfaces") {
        for (i, mut ours) in detected.into_iter().enumerate() {
            let small = surfaces::small_areas(&ours, 15.);
            surfaces::fill_small_areas(&mut ours, &small);
            check(report, "prepare_fill_surfaces", i, &ours, &prepared[i]);
        }
    }
    if report.wants("discover_vertical_shells") {
        let theirs = steps("discover_vertical_shells");
        let cached = |i: usize| Shell::new(&slices[i], &fills[i], flow(i, 0.42));
        let shells: Vec<_> = (0..count).map(cached).collect();
        let mode = vertical_shell();
        let seen: Vec<_> = match &*mode {
            "partial" => shells.iter().map(Shell::partial).collect(),
            _ => shells.clone(),
        };
        let near = |settings: &surfaces::ShellSettings, distances: Vec<f64>, layers: Vec<usize>| {
            let reach = settings.reach(distances.into_iter());
            surfaces::Near {
                next: layers.first().map(|&l| islands[l].as_slice()),
                shells: reach.map(|reach| layers[..reach].iter().map(|&l| &seen[l]).collect()),
            }
        };
        let bottom = |i: usize| zs[i][0] - zs[i][1];
        for (i, mut ours) in prepared.into_iter().enumerate() {
            let (above, below): (Vec<_>, Vec<_>) = ((i + 1..count).collect(), (0..i).rev().collect());
            let up = above.iter().map(|&l| zs[l][0] - zs[i][0]).collect();
            let down = below.iter().map(|&l| bottom(i) - bottom(l)).collect();
            let above = near(&SHELLS[0], up, above);
            let below = near(&SHELLS[1], down, below);
            let flows = [flow(i, 0.42), flow(i, 0.42)];
            if mode != "disabled" {
                surfaces::vertical_shells(&mut ours, &shells[i], &above, &below, flows);
            }
            check(report, "discover_vertical_shells", i, &ours, &theirs[i]);
        }
    }
    if report.wants("process_external_surfaces") {
        let shelled = steps("discover_vertical_shells");
        let theirs = steps("process_external_surfaces");
        for (i, surfaces) in shelled.iter().enumerate() {
            let flows = external::Flows {
                external: flow(i, 0.42),
                inner: flow(i, 0.45),
                solid: flow(i, 0.42),
            };
            let ours = external::process(surfaces, &flows, 2, None);
            let ours = external::fill_small_areas(&ours, &surfaces::small_areas(&ours, 15.));
            check(report, "process_external_surfaces", i, &ours, &theirs[i]);
        }
    }
    if report.wants("discover_horizontal_shells") {
        let mut ours = steps("process_external_surfaces");
        if vertical_shell() == "disabled" {
            ours = horizontal_shells(&slices, ours, &zs, flow);
        }
        for (i, (ours, theirs)) in ours.iter().zip(&steps("discover_horizontal_shells")).enumerate() {
            check(report, "discover_horizontal_shells", i, ours, theirs);
        }
    }
    for [from, to] in [
        ["discover_horizontal_shells", "clip_fill_surfaces"],
        ["bridge_over_infill", "combine_adaptive_infill"],
        ["combine_adaptive_infill", "combine_infill"],
    ] {
        if report.wants(to) {
            for (i, (ours, theirs)) in steps(from).iter().zip(&steps(to)).enumerate() {
                check(report, to, i, ours, theirs);
            }
        }
    }
    if report.wants("bridge_over_infill") {
        let clipped = steps("clip_fill_surfaces");
        let theirs = steps("bridge_over_infill");
        let layer = |i: usize| infill_bridges::Layer {
            surfaces: &clipped[i],
            fill: &fills[i],
            print_z: zs[i][0],
            solid: flow(i, 0.42),
            dense: false,
        };
        let layers: Vec<_> = (0..count).map(layer).collect();
        for (i, ours) in bridge_over_infill(&layers, &zs).iter().enumerate() {
            check(report, "bridge_over_infill", i, ours, &theirs[i]);
        }
    }
    if report.wants("discover_sub_top_surfaces") {
        let combined = steps("combine_infill");
        let theirs = steps("discover_sub_top_surfaces");
        for i in 0..count {
            let mut ours = combined[i].clone();
            if let Some(upper) = combined.get(i + 1) {
                surfaces::sub_tops(&mut ours, upper, flow(i, 0.42));
            }
            check(report, "discover_sub_top_surfaces", i, &ours, &theirs[i]);
        }
    }
}

/// A `SurfaceFill`.
fn group(value: &Value) -> Group {
    let (surface, params) = (&value["surface"], &value["params"]);
    let float = |v: &Value| v.as_f64().unwrap() as f32;
    let flow = &params["flow"];
    Group {
        kind: kind(&surface["surface_type"]),
        areas: expolygons(&value["expolygons"]),
        within_walls: expolygons(&value["no_overlap_expolygons"]),
        pattern: match params["pattern"].as_u64().unwrap() {
            1 => Pattern::Rectilinear,
            2 => Pattern::Grid,
            7 => Pattern::Gyroid,
            10 => Pattern::Monotonic,
            11 => Pattern::MonotonicLine,
            19 => Pattern::Concentric,
            24 => Pattern::FloatingConcentric,
            pattern => panic!("pattern {pattern}"),
        },
        flow: Flow {
            width: float(&flow["width"]),
            height: float(&flow["height"]),
            spacing: float(&flow["spacing"]),
            nozzle: float(&flow["nozzle_diameter"]),
            bridge: flow["bridge"].as_bool().unwrap(),
        },
        role: role(&params["extrusion_role"]),
        bridge_angle: surface["bridge_angle"].as_f64().unwrap(),
        bridge: params["bridge"].as_bool().unwrap(),
        spacing: params["spacing"].as_f64().unwrap(),
        density: float(&params["density"]),
    }
}

/// The fill settings of every fixture.
const FILLS: Choice = Choice {
    sparse: Pattern::Rectilinear,
    density: 15.,
    solid: Pattern::Rectilinear,
    sub_top: Pattern::Monotonic,
    top: Pattern::MonotonicLine,
    bottom: Pattern::Monotonic,
    narrow: true,
};

fn phase(layer: usize) -> Phase {
    Phase { odd: layer % 2 == 1, ..Phase::default() }
}

fn heights(dump: &Dump) -> Vec<f32> {
    dump.layers("layers", "layer").map(|(_, l)| l["height"].as_f64().unwrap() as f32).collect()
}

fn fill_flows(layer: usize, height: f32) -> Flows {
    let flow = |width| Flow::new(if layer == 0 { 0.5 } else { width }, height, NOZZLE);
    let sparse_spacing = Flow::new(0.45, 0.2, NOZZLE).spacing;
    let (solid, internal_bridge) = (flow(0.42), Flow::bridging(NOZZLE, NOZZLE));
    Flows { sparse: flow(0.45), solid, top: solid, bridge: solid, internal_bridge, sparse_spacing }
}

/// The groups of areas from the surfaces that Studio had.
fn check_groups(dump: &Dump, report: &mut Report) {
    let heights = heights(dump);
    let surfaces: Vec<_> = dump
        .layers("discover_sub_top_surfaces", "fill_surfaces")
        .map(|(_, value)| typed(value))
        .collect();
    let records = dump.0.get(&("surface_fills".into(), "surface_fill".into()));
    for (layer, own) in surfaces.iter().enumerate() {
        let records = records.and_then(|r| r.get(&(layer as i64)));
        let theirs: Vec<_> = records.into_iter().flatten().map(group).collect();
        let within = expolygons(dump.at("perimeters", "fill_no_overlap", layer as i64).unwrap());
        let lower = layer.checked_sub(1).map(|l| surfaces[l].as_slice());
        let ours =
            fill::group::groups(own, lower, &within, &fill_flows(layer, heights[layer]), &FILLS);
        if ours != theirs && std::env::var_os("SHOW").is_some() {
            let show = |g: &[Group]| {
                g.iter().for_each(|g| {
                    let line = format!("{g:?}").replace("ExPolygon", "\n    ");
                    eprintln!("  {}", line.chars().take(400).collect::<String>());
                });
            };
            eprintln!("{} groups {layer}", report.case);
            show(&ours);
            eprintln!(" Studio");
            show(&theirs);
        }
        report.check("surface_fills", layer as i64, ours == theirs);
    }
}

/// Lines of the groups that Studio had: each one among all the fills of the layer, and all
/// of them with the gaps between walls as the whole layer.
fn check_fills(dump: &Dump, report: &mut Report) {
    let heights = heights(dump);
    let surfaces: Vec<_> = dump
        .layers("discover_sub_top_surfaces", "fill_surfaces")
        .map(|(_, value)| typed(value))
        .collect();
    let below = |layer: usize| {
        let Some(lower) = layer.checked_sub(1) else { return Below::default() };
        let flows = fill_flows(lower, heights[lower]);
        let mark = std::env::var("DETECT_FLOATING").as_deref() != Ok("0");
        let lowest = lower.checked_sub(1).map(|l| surfaces[l].as_slice());
        let own = &surfaces[lower];
        let lines = infill_bridges::sparse_lines(own, lowest, &flows, &FILLS, &phase(lower));
        Below::new(own, &lines, &flows.sparse, mark)
    };
    let records = dump.0.get(&("surface_fills".into(), "surface_fill".into()));
    for (layer, theirs) in dump.layers("fills", "fills") {
        let theirs = entities(theirs);
        let records = records.and_then(|r| r.get(&layer)).into_iter().flatten();
        let groups: Vec<_> = records.map(group).collect();
        let below = if groups.iter().any(|g| g.pattern == Pattern::FloatingConcentric) {
            below(layer as usize)
        } else {
            Below::default()
        };
        let mut all = Vec::new();
        for group in &groups {
            let step = match group.pattern {
                Pattern::Rectilinear => "fill_rectilinear",
                Pattern::Grid => "fill_grid",
                Pattern::Gyroid => "fill_gyroid",
                Pattern::Monotonic => "fill_monotonic",
                Pattern::MonotonicLine => "fill_top",
                Pattern::Concentric => "fill_concentric",
                Pattern::FloatingConcentric => "fill_floating",
            };
            if !report.wants("fills") && !report.wants(step) {
                continue;
            }
            for ours in fill::fill(group, &below, &phase(layer as usize)).unwrap() {
                let same = theirs.contains(&ours);
                if !same {
                    // The closest one of theirs.
                    let near = theirs.iter().find(|t| t.first_point() == ours.first_point());
                    let near = near.map_or(&[][..], std::slice::from_ref);
                    let what = format!("{} {step} {layer} {:?}", report.case, group.kind);
                    show_difference(&what, std::slice::from_ref(&ours), near);
                }
                report.check(step, layer, same);
                all.push(ours);
            }
        }
        if report.wants("fills") {
            let gaps = entities(dump.at("perimeters", "thin_fills", layer).unwrap());
            all.extend(gaps.into_iter().map(|gap| {
                Entity::Collection(Collection { entities: vec![gap], no_sort: false })
            }));
            report.check("fills", layer, all == theirs);
        }
    }
}

/// Arcs in the walls or fills that Studio had.
fn check_arcs(dump: &Dump, report: &mut Report, step: &'static str, [from, kind]: [&str; 2]) {
    for (layer, value) in dump.layers(from, kind) {
        let mut ours = entities(value);
        arcs::simplify_entities(&mut ours, WALLS.resolution, WALLS.arcs);
        let theirs = entities(dump.at(step, kind, layer).unwrap());
        show_difference(&format!("{} {step} {layer}", report.case), &ours, &theirs);
        report.check(step, layer, ours == theirs);
    }
}

const SPEEDS: Speeds = Speeds {
    walls: WallSpeeds {
        inner_wall: 300.,
        outer_wall: 200.,
        overhangs: Some([0., 50., 30., 10., 10.]),
        bridge: 50.,
        first_layer: Some(50.),
        flow: 21.,
        smoothing: 150.,
    },
    sparse: 270.,
    solid: 250.,
    vertical_shell: 200.,
    top: 200.,
    gap: 250.,
    first_layer_infill: 105.,
    small_loop: 100.,
    small_radius: 0.,
    base: 50.,
};

/// Every path in the order of printing, over the whole print, with the walls and fills that
/// Studio had.
fn check_order(dump: &Dump, report: &mut Report, seams: &[Seams]) {
    let (gap, smooth) = (40000. * 0.15, Some(&SPEEDS.walls));
    let loops = |on_bed| Loops { clockwise: false, gap, smooth, on_bed, bridges_on_bed: on_bed };
    let shift = polygon(&serde_json::json!([dump.at("object", "object", -1).unwrap()["shift"]]));
    let mut head = Head::new(Point::default());
    let mut brim = Vec::new();
    if let Some(list) = dump.at("brim", "brim", -1) {
        brim = order::brim(&mut head, entities(list), loops(true));
    }
    let printed: Vec<_> = brim.clone();
    let mut layers = Vec::new();
    let mut head = head.moved_to(shift.points[0]);
    let all = |step: &str, kind: &str, layer| {
        let records = dump.0.get(&(step.into(), kind.into())).and_then(|r| r.get(&layer));
        records.into_iter().flatten()
    };
    for (layer, islands) in dump.layers("lslices", "expolygons") {
        let islands = expolygons(islands);
        let collections = |step, kind| -> Vec<_> {
            let of = |e| if let Entity::Collection(c) = e { c } else { panic!("not nested") };
            entities(dump.at(step, kind, layer).unwrap()).into_iter().map(of).collect()
        };
        let walls = collections("simplify_wall", "perimeters");
        let fills = collections("simplify_infill", "fills");
        if layer > 0 {
            head.wipe(scale(2.));
        }
        let first = all("visit", "island", layer).next();
        let at = first.map(|v| polygon(&serde_json::json!([v["last_pos"]])).points[0]);
        if layer > 0 || brim.is_empty() {
            let same = at.is_none_or(|at| at == head.at);
            if !same && std::env::var_os("SHOW").is_some() {
                eprintln!("{} wipe {layer}: {:?}, Studio {at:?}", report.case, head.at);
            }
            report.check("layer_wipe", layer, same);
        }
        head.at = at.unwrap_or(head.at);
        let mut placed = all("seam_placed", "loop", layer);
        let mut same_places = true;
        let mut ours = std::mem::take(&mut brim);
        let layer_order = order::Layer { islands: &islands, walls: &walls, fills: &fills };
        for island in order::islands(&layer_order) {
            ours.extend(order::island(&mut head, island, loops(layer == 0), |l, _| {
                seams[layer as usize].place(l);
                let theirs = placed.next().map(|theirs| entity(&theirs["loop"]));
                let ours = Entity::Loop(l.clone());
                same_places &= theirs.as_ref() == Some(&ours);
                let what = format!("{} seam_placed {layer}", report.case);
                show_difference(&what, &[ours], theirs.as_slice());
            }));
        }
        report.check("seam_placed", layer, same_places && placed.next().is_none());
        let paths = |s: &order::Stroke| {
            let part = s.part;
            s.paths.iter().map(move |p| (part, p.clone())).collect::<Vec<_>>()
        };
        let mut strokes = ours.clone();
        let ours: Vec<_> = ours.iter().flat_map(paths).collect();
        let part = |v: &Value| match v["description"].as_str().unwrap() {
            "brim" => Part::Brim,
            "perimeter" => Part::Wall,
            "infill" => Part::Infill,
            part => panic!("part {part}"),
        };
        let theirs: Vec<_> =
            all("extrude", "path", layer).map(|v| (part(v), path(&v["path"]))).collect();
        let paths = |l: &[(Part, Path)]| -> Vec<_> {
            l.iter().map(|(_, p)| Entity::Path(p.clone())).collect()
        };
        show_difference(&format!("{} order {layer}", report.case), &paths(&ours), &paths(&theirs));
        report.check("order", layer, ours == theirs);
        let height = dump.at("layers", "layer", layer).unwrap()["print_z"].as_f64().unwrap();
        let slices = typed(dump.at("detect_surfaces_type", "slices", layer).unwrap());
        strokes.drain(..if layer == 0 { printed.len() } else { 0 });
        layers.push(PrintedLayer { print_z: height, islands, slices, walls, strokes });
    }
    check_motion(report, &printed, &layers, shift.points[0]);
}

struct PrintedLayer {
    print_z: f64,
    islands: ExPolygons,
    slices: Vec<Surface>,
    walls: Vec<Collection>,
    strokes: Vec<order::Stroke>,
}

const MOTION: motion::Settings = motion::Settings {
    nozzle: [0., 2.],
    retraction: 0.8,
    retract_speed: 30.,
    unretract_speed: 30.,
    min_travel: 1.,
    on_layer_change: true,
    wipe: Some(2.),
    before_wipe: 0.,
    hop: 0.4,
    hop_above: 0.,
    hop_below: 249.,
    lift: None,
    bed: Some([[0., 0.], [256., 256.]]),
    wall_distance: Some(0.45),
    travel_speed: 500.,
    accelerations: motion::Accelerations {
        default: 10000,
        first_layer: 500,
        outer_wall: 5000,
        inner_wall: 0,
        sparse: 10000,
        top: 2000,
        travel: 10000,
        first_layer_travel: 6000,
        short_travel: 250,
        limit: 20000,
    },
};

/// Moves of a listing with or without their speeds, one list for each layer.
fn moves(listing: &str, speeds: bool) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for line in listing.lines() {
        if line.starts_with("; CHANGE_LAYER") {
            out.push(Vec::new());
        } else if line.starts_with("; filament end gcode") {
            break;
        }
        let Some(layer) = out.last_mut() else { continue };
        if ["G1 ", "G2 ", "G3 ", "G17", "M204 "].iter().any(|k| line.starts_with(k)) {
            // Studio forgets a mark on paths that never slow down.
            let line = line.split(';').next().unwrap();
            let line: Vec<_> = line.split_whitespace().filter(|w| speeds || !w.starts_with('F')).collect();
            if line != ["G1"] {
                layer.push(line.join(" "));
            }
        }
    }
    out
}

/// Every move of the print, against Studio's G-code.
fn check_motion(report: &mut Report, brim: &[order::Stroke], layers: &[PrintedLayer], shift: Point) {
    let path = std::env::var("GCODE").unwrap();
    let theirs = std::fs::read_to_string(path).unwrap();
    let theirs = [false, true].map(|speeds| moves(&theirs, speeds));
    let overhangs: Vec<_> = (0..layers.len())
        .map(|i| {
            let below = i.checked_sub(1).map(|i| &layers[i].islands);
            (layers[i].print_z, Overhangs::new(&layers[i].islands, below, 0.42))
        })
        .collect();
    let mut nozzle = State::default();
    let per_mm3 = 0.98 / (1.75 * 1.75 * 0.25 * std::f64::consts::PI);
    let cooling = cooling::Settings { layer_time: Some(4.), slowest: 20., overhang_fan: Some(3) };
    let mut editor = Editor::new(500.);
    // `process_layer()` leaves out layers where nothing is printed.
    let printed = layers.iter().rposition(|layer| !layer.strokes.is_empty());
    for (i, layer) in layers.iter().enumerate().filter(|(_, l)| !l.strokes.is_empty()) {
        let near = overhangs.iter().filter(|(z, _)| motion::is_near(*z, layer.print_z));
        let instances = [Instance { shift, overhangs: near.map(|(_, o)| o).collect() }];
        let mut printer = Printer::new(&MOTION, &instances, nozzle);
        printer.change_layer(layer.print_z, i == 0, i == 1, None);
        let inside = Inside::new(&layer.slices, &layer.walls);
        if i == 0 {
            printer.set_origin(Point::default());
            for s in brim {
                printer.stroke(s, &inside, |p| SPEEDS.printed(p, true, s.loop_length));
            }
        }
        printer.set_origin(shift);
        for s in &layer.strokes {
            printer.stroke(s, &inside, |p| SPEEDS.printed(p, i == 0, s.loop_length));
        }
        let mut commands = std::mem::take(&mut printer.commands);
        commands.iter_mut().for_each(|command| command.feed(per_mm3));
        let mut text = editor.layer(&commands, &cooling).write(&commands).text;
        if Some(i) == printed {
            printer.finish(None);
            for command in std::mem::take(&mut printer.commands) {
                text += &format!("{command}\n");
            }
        }
        nozzle = printer.now;
        for (step, theirs) in ["motion", "feeds"].into_iter().zip(&theirs) {
            let ours = moves(&text, step == "feeds").remove(0);
            let none = Vec::new();
            let theirs = theirs.get(i).unwrap_or(&none);
            if &ours != theirs && std::env::var_os("SHOW").is_some() {
                let at = ours.iter().zip(theirs).take_while(|(a, b)| a == b).count();
                let near = |l: &[String]| l[at.saturating_sub(3).min(l.len())..(at + 3).min(l.len())].join(" | ");
                let (ours, theirs) = (near(&ours), near(theirs));
                eprintln!("{} {step} {i} line {at}\n  ours   {ours}\n  studio {theirs}", report.case);
            }
            let count = ours.len().max(theirs.len());
            let same = ours.iter().zip(theirs).filter(|(a, b)| a == b).count();
            report.lines = [report.lines[0] + count, report.lines[1] + same];
            report.check(step, i as i64, &ours == theirs);
        }
    }
}

/// Compares the walls and candidates of a layer: Studio's records of a step in the seam placer.
fn same_seams(ours: &LayerSeams, theirs: &Value, step: &str) -> bool {
    let numbers = |v: &Value| -> Point3 {
        std::array::from_fn(|i| v[i].as_f64().unwrap() as f32)
    };
    let number = |v: &Value, k: &str| v[k].as_f64().unwrap() as f32;
    let index = |v: &Value, k: &str| v[k].as_u64().unwrap() as usize;
    let candidate = |(ours, theirs): (&Candidate, &Value)| {
        let scored = step != "seam_candidates";
        ours.position == numbers(&theirs["position"])
            && ours.angle == number(theirs, "local_ccw_angle")
            && (!scored || ours.visibility == number(theirs, "visibility"))
            && (!scored || ours.overhang == number(theirs, "overhang"))
    };
    let wall = |(ours, theirs): (&Wall, &Value)| {
        let placed = matches!(step, "seam_picked" | "seam_aligned");
        let aligned = theirs["finalized"].as_bool().unwrap();
        (ours.start, ours.end) == (index(theirs, "start_index"), index(theirs, "end_index"))
            && ours.width == number(theirs, "flow_width")
            && (!placed || ours.seam == index(theirs, "seam_index"))
            && ours.aligned == aligned.then(|| numbers(&theirs["final_seam_position"]))
    };
    let (walls, points) = (&theirs["perimeters"], &theirs["points"]);
    let (walls, points) = (walls.as_array().unwrap(), points.as_array().unwrap());
    ours.walls.len() == walls.len()
        && ours.candidates.len() == points.len()
        && ours.walls.iter().zip(walls).all(wall)
        && ours.candidates.iter().zip(points).all(candidate)
}

/// The visibility of the part, from its STL file.
fn visibility() -> Visibility {
    let bytes = std::fs::read(std::env::var("PART").unwrap()).unwrap();
    let mesh = mesh::parse_stl(&bytes).unwrap();
    let frame = mesh::ObjectFrame::new(mesh.bounds().unwrap());
    let surface = mesh.surface();
    Visibility::new(&frame.placed(&surface), &surface.triangles, frame.to_layers())
}

/// The seams of an object.
fn check_seams(dump: &Dump, report: &mut Report) -> Vec<Seams> {
    let mut seams = Vec::new();
    let check = |report: &mut Report, step, layer, ours: &LayerSeams| {
        let same = same_seams(ours, dump.at(step, "seams", layer).unwrap(), step);
        report.check(step, layer, same);
    };
    let mut below = None;
    let visibility = visibility();
    for (layer, islands) in dump.layers("lslices", "expolygons") {
        let islands = expolygons(islands);
        let of = |e| if let Entity::Collection(c) = e { c } else { panic!("not nested") };
        let walls = entities(dump.at("simplify_wall", "perimeters", layer).unwrap());
        let walls: Vec<_> = walls.into_iter().map(of).collect();
        let place = dump.at("layers", "layer", layer).unwrap();
        let number = |k: &str| place[k].as_f64().unwrap();
        let (slice_z, height) = (number("slice_z"), number("height"));
        let width = if layer == 0 { 0.5 } else { 0.42 };
        let slice_z = slice_z as f32;
        let input = seam::Layer { walls: &walls, slice_z, width, nozzle: NOZZLE, inner: false };
        let mut ours = LayerSeams::new(&input, |position| visibility.at(position));
        check(report, "seam_candidates", layer, &ours);
        if let Some(below) = &below {
            ours.add_overhangs(below, height, false);
        }
        check(report, "seam_scores", layer, &ours);
        below = Some(Outline::new(&islands));
        seams.push((layer, ours));
    }
    let (layers, mut seams): (Vec<_>, Vec<_>) = seams.into_iter().unzip();
    seam::align(&mut seams, Position::Aligned);
    for (&layer, ours) in layers.iter().zip(&seams) {
        check(report, "seam_aligned", layer, ours);
    }
    seams.into_iter().map(|layer| layer.chosen(Position::Aligned)).collect()
}

#[derive(Default)]
struct Tally {
    layers: usize,
    differ: Vec<i64>,
}

struct Report<'a> {
    case: &'a str,
    only: &'a [String],
    steps: Vec<(&'static str, Tally)>,
    /// Lines of G-code and how many of them are Studio's.
    lines: [usize; 2],
}

impl Report<'_> {
    fn wants(&self, step: &str) -> bool {
        self.only.is_empty() || self.only.iter().any(|s| s == step)
    }

    fn check(&mut self, step: &'static str, layer: i64, same: bool) {
        let known = self.steps.iter().position(|(name, _)| *name == step);
        let i = known.unwrap_or_else(|| {
            self.steps.push((step, Tally::default()));
            self.steps.len() - 1
        });
        let tally = &mut self.steps[i].1;
        tally.layers += 1;
        if !same {
            tally.differ.push(layer);
        }
    }
}

const NOZZLE: f32 = 0.4;

fn external(first: bool) -> Flow {
    Flow::new(if first { 0.5 } else { 0.42 }, 0.2, NOZZLE)
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let dump = Dump::read();
    let mut report = Report { case: &args[0], only: &args[1..], steps: Vec::new(), lines: [0; 2] };
    if report.wants("placement") {
        let bytes = std::fs::read(std::env::var("PART").unwrap()).unwrap();
        let mesh = mesh::parse_stl(&bytes).unwrap();
        let frame = mesh::ObjectFrame::new(mesh.bounds().unwrap());
        let [x, y, _] = frame.center();
        let surface = mesh.surface();
        let excluded = [[0., 0.], [18., 0.], [18., 28.], [0., 28.]];
        let bed = studio::arrange::Bed { size: [256.; 2], excluded: &excluded, clearance: None };
        let placed = studio::arrange::place(&surface.vertices, [x, y], bed).unwrap();
        let [u, v] = placed.offset.map(studio::scale);
        let ours = clipper6::Point { x: u as i32, y: v as i32 };
        let object = dump.at("object", "object", -1).unwrap();
        let theirs = polygon(&serde_json::json!([object["shift"]])).points[0];
        let [x, y] = frame.shift();
        let theirs = clipper6::Point { x: theirs.x - x as i32, y: theirs.y - y as i32 };
        if ours != theirs {
            eprintln!("{} placement: {ours:?}, Studio {theirs:?}", report.case);
        }
        // We do not turn the slices of a part.
        report.check("placement", 0, ours == theirs && placed.angle == 0.);
    }
    if report.wants("heights") {
        let bytes = std::fs::read(std::env::var("PART").unwrap()).unwrap();
        let bounds = mesh::parse_stl(&bytes).unwrap().bounds().unwrap();
        let object = mesh::ObjectFrame::new(bounds).height(bounds);
        let heights = mesh::studio::LayerHeights { first: 0.2, height: 0.2, least: 0.08, object };
        let mut ours = heights.tops(100_000).into_iter();
        for (i, layer) in dump.layers("layers", "layer") {
            let theirs = layer["print_z"].as_f64().map(f64::to_bits);
            report.check("heights", i, ours.next().map(f64::to_bits) == theirs);
        }
        report.check("heights", -1, ours.next().is_none());
    }
    if report.wants("slice_loops") {
        let bytes = std::fs::read(std::env::var("PART").unwrap()).unwrap();
        let mesh = mesh::parse_stl(&bytes).unwrap();
        let bounds = mesh.bounds().unwrap();
        let shift = mesh::ObjectFrame::new(bounds).shift();
        let count = dump.layers("layers", "layer").count();
        let planes: Vec<_> = (0..count).map(|i| (0.1 + 0.2 * i as f64) as f32).collect();
        let (side, height) = (mesh::PlaneSide::Below, mesh::MeshHeight::Centered);
        let cuts = mesh::slice_mesh_in_frame(&mesh, -bounds.min[2], &planes, side, height);
        for (layer, loops) in dump.layers("slice_loops", "polygons") {
            let theirs: Vec<_> = loops.as_array().unwrap().iter().map(polygon).collect();
            let local = |p: &[i64; 2]| clipper6::Point { x: (p[0] - shift[0]) as i32, y: (p[1] - shift[1]) as i32 };
            let ours: Vec<clipper6::Polygon> = cuts.rings[layer as usize]
                .iter()
                .map(|ring| ring.iter().map(local).collect::<Vec<_>>().into())
                .collect();
            report.check("slice_loops", layer, ours == theirs);
        }
    }
    if report.wants("slices") {
        for (layer, loops) in dump.layers("slice_loops", "polygons") {
            let loops: Vec<_> = loops.as_array().unwrap().iter().map(polygon).collect();
            let ours = slices::close_loops(&loops, 0.049, 0.0025);
            let same = dump.at("slices_closed", "expolygons", layer).map(expolygons) == Some(ours);
            report.check("slices", layer, same);
        }
    }
    if report.wants("elephant_foot")
        && let Some(closed) = dump.at("slices_closed", "expolygons", 0)
    {
        let closed = expolygons(closed);
        let ours = elephant_foot::compensate(&closed, external(true), 0.15);
        let same = dump.at("elephant_foot", "surfaces", 0).map(surfaces) == Some(ours);
        report.check("elephant_foot", 0, same);
    }
    if report.wants("islands") {
        for (layer, islands) in dump.layers("elephant_foot", "lslices") {
            let source = dump.at("slices_closed", "expolygons", layer).map(expolygons);
            let ours = source.map(|source| slices::chain_islands(&source));
            report.check("islands", layer, ours == Some(expolygons(islands)));
        }
    }
    if report.wants("bottom") {
        let before: Vec<_> =
            dump.layers("elephant_foot", "surfaces").map(|(_, value)| surfaces(value)).collect();
        let heights = dump.layers("layers", "layer").map(|(_, l)| l["print_z"].as_f64().unwrap());
        let low = slices::low_layers(&heights.collect::<Vec<_>>());
        let repairs = slices::bottom_repairs(&before, low, external(true).scaled_width());
        for (layer, after) in dump.layers("fix_slicing_errors", "surfaces") {
            let i = layer as usize;
            let (ours, islands) = match repairs.get(i) {
                Some(&slices::Repair::CopyFrom(donor)) => {
                    let ours = slices::replaced(&before[donor]);
                    let islands = slices::chain_islands(&ours);
                    (ours, islands)
                }
                _ => {
                    let islands = dump.at("elephant_foot", "lslices", layer).unwrap();
                    (before[i].clone(), expolygons(islands))
                }
            };
            let theirs = dump.at("lslices", "expolygons", layer).map(expolygons);
            let same = ours == surfaces(after) && theirs == Some(islands);
            report.check("bottom", layer, same);
            if repairs.get(i).is_some() {
                eprintln!("{} layer {layer}: {:?}", report.case, repairs[i]);
            }
        }
    }
    if report.wants("brim")
        && let Some(islands) = dump.at("lslices", "expolygons", 0).map(expolygons)
    {
        let object = dump.at("object", "object", -1).unwrap();
        let shift = polygon(&serde_json::json!([object["shift"]])).points;
        let before = dump.layers("elephant_foot", "surfaces").map(|(_, value)| surfaces(value));
        let first: Vec<_> = before.take(1).collect();
        let repaired = slices::bottom_repairs(&first, 1, external(true).scaled_width());
        let layer = i64::from(!repaired.is_empty());
        let volume = dump.at("slices_closed", "expolygons", layer).map(expolygons).unwrap();
        let height = std::env::var("HEIGHT").unwrap().parse().unwrap();
        let object = brim::Object {
            brimmed: brim::brimmed_islands(&islands, &volume, 0.012),
            islands,
            height,
            shifts: shift,
        };
        let settings = brim::Settings {
            auto: brim::AutoWidth { adhesion: 1., max_speed: 300. },
            gap: 0.1,
            flow: Flow::new(0.5, 0.2, NOZZLE),
            bed: vec![[0., 0.], [256., 0.], [256., 256.], [0., 256.]],
            excluded: vec![[0., 0.], [18., 0.], [18., 28.], [0., 28.]],
        };
        let area = brim::areas(std::slice::from_ref(&object), &settings);
        let ours = brim::loops(&area[0], settings.flow);
        let theirs = dump.at("brim", "brim", -1).map_or(vec![], |brim| {
            let paths = brim.as_array().unwrap().iter().map(|e| &e["paths"][0]["points"]);
            paths.map(|points| Polyline::from(polygon(points).points)).collect()
        });
        if !theirs.is_empty() || !ours.is_empty() {
            eprintln!("{} brim: {} loops, Studio {}", report.case, ours.len(), theirs.len());
        }
        report.check("brim", 0, ours == theirs);
    }
    if report.wants("perimeters") {
        check_walls(&dump, &mut report);
    }
    check_surfaces(&dump, &mut report);
    if report.wants("surface_fills") {
        check_groups(&dump, &mut report);
    }
    check_fills(&dump, &mut report);
    for (step, source) in [
        ("simplify_wall", ["perimeters", "perimeters"]),
        ("simplify_infill", ["fills", "fills"]),
    ] {
        if report.wants(step) {
            check_arcs(&dump, &mut report, step, source);
        }
    }
    if report.wants("order") {
        let seams = check_seams(&dump, &mut report);
        check_order(&dump, &mut report, &seams);
    }
    for (step, tally) in &report.steps {
        let differ = &tally.differ;
        let first = differ.first().map_or(String::new(), |l| format!(", first {l}"));
        println!("{} {step}: {} layers, {} differ{first}", report.case, tally.layers, differ.len());
    }
}
