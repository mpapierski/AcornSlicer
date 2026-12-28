// SPDX-License-Identifier: AGPL-3.0-only
//! What the graph of stages promises, checked on the parts of the corpus:
//!
//! - The listing and the output of every stage are the same with 1, 3 and all threads, and in
//!   another process.
//! - After an edit of a setting, of the mesh or of a place on the plate, reused and computed
//!   stages make up what a cold slice gives. Undoing the edit computes nothing.
//! - No stage runs again without another output because of settings that it does not read.
//! - Moving one of two parts runs none of the stages that make the paths of a part.
//! - Undoing an edit also computes nothing with the cache of the app, but for the parts in
//!   `TOO_LARGE`.
//!
//! If objects are printed one after another, all of that is for the part and a small box.
//!
//! A stage that runs again and gives the same output has one of two causes. Either a stage
//! before it gave another output than in the slice before the edit. That is what a graph is
//! for, and it only gets counted. Or nothing before it changed, so that the new key can only
//! come from settings: its own, or those that a projection mixed into its input. That breaks
//! the promise, with one exception. A stage for a whole object or plate may name the setting
//! among those that it reads (`Report::setting_inputs()`), as one part of its work may need it
//! even if this part of the corpus does not. A stage for a layer may only do that with the
//! settings that `exceptions.rs` has for it.
//!
//! `EDITS` and `SWITCHES` are few enough for the whole corpus. With `--every-setting` each number
//! among the settings changes, from each of `STARTS`. `--from` takes one of these in both cases.
//! With `--undo` only the last promise is checked, with three slices, or five if a part is too large.
use crate::{Result, name, plate, slice};
use exceptions::{WIDTHS, may_repeat};
use mesh::{Mesh, Plate};
use profiles::Resolved;
use slicer::{
    Action, Address, Behind, Branch, DEFAULT_CACHE_BYTES, Event, Fingerprint, LayerId, Node, OptionKey, Plan,
    PrintOptions, Report, Sequence, Slicer, VerticalShell,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[path = "../../../slicer/tests/studio/exceptions.rs"]
mod exceptions;

/// Room for the largest part twice, before and after an edit. The app has `DEFAULT_CACHE_BYTES`,
/// and drops the results that were not used for the longest time if they need more.
const CACHE_BYTES: usize = 3 << 30;

/// Parts whose slices before and after an edit do not fit into the cache of the app together, so
/// that it computes some results again to undo the edit. They need 408, 567 and 432 MiB of its 384,
/// and the largest other part 301. A part that does not fit any more needs a smaller `Stage::bytes()`
/// or a larger cache. This list is only for parts that were too large from the start.
const TOO_LARGE: [&str; 3] = ["development-gear", "held-out-torture", "reserve-cap"];

/// More uses of stages than the cache has room for. The thinnest layers give a tall part
/// hundreds of thousands, while the largest one of the corpus has 23,000.
const TOO_MANY_RUNS: usize = 150_000;

type Edit = (OptionKey, f32);
/// An edit of settings that are not numbers.
type Switch = fn(&mut PrintOptions);

/// Settings and what they are multiplied by, or their new value if they are zero.
const EDITS: [Edit; 27] = [
    (OptionKey::WallSpeed, 0.75),
    (OptionKey::InnerWallSpeed, 0.75),
    (OptionKey::SmallLoopRadius, 8.),
    (OptionKey::InfillSpeed, 0.75),
    (OptionKey::TravelSpeed, 0.8),
    (OptionKey::Infill, 2.),
    (OptionKey::SparsePattern, 2.),
    (OptionKey::InfillDirection, 0.6),
    (OptionKey::OuterAccel, 0.8),
    (OptionKey::TravelAccel, 0.8),
    (OptionKey::MinLayerTime, 2.),
    (OptionKey::RetractDistance, 1.25),
    (OptionKey::WipeDistance, 0.5),
    (OptionKey::HopHeight, 1.5),
    (OptionKey::SeamGap, 1.5),
    (OptionKey::WallSeam, 1.),
    (OptionKey::SeamsAvoidOverhangs, 1.),
    (OptionKey::TopLayers, 0.8),
    (OptionKey::BottomLayers, 1.34),
    (OptionKey::MinimumSparseArea, 0.6),
    (OptionKey::SingleTopWall, 0.),
    (OptionKey::TopAreaThreshold, 0.75),
    (OptionKey::GapFilter, 1.),
    (OptionKey::InfillOverlap, 1.4),
    (OptionKey::BridgeAngle, 30.),
    (OptionKey::BridgeFlow, 0.9),
    (OptionKey::ThickBridges, 1.),
];

const STANDARD: &str = "Standard";

/// Edits of settings that are no numbers.
const SWITCHES: [(&str, Switch); 5] = [
    ("Vertical shells: enabled", |o| o.planning.vertical_shell = VerticalShell::Enabled),
    ("Vertical shells: partial", |o| o.planning.vertical_shell = VerticalShell::Partial),
    ("Vertical shells: disabled", |o| o.planning.vertical_shell = VerticalShell::Disabled),
    ("Floating shells not detected", |o| o.planning.detect_floating_vertical_shell = false),
    ("Narrow infill not detected", |o| o.planning.detect_narrow_internal_solid_infill = false),
];

/// Configurations to start from, as edits of the standard one.
const STARTS: [(&str, &[Edit], Switch); 20] = [
    (STANDARD, &[], |_| {}),
    ("No infill", &[(OptionKey::Infill, 0.)], |_| {}),
    ("Gyroids", &[(OptionKey::SparsePattern, 2.)], |_| {}),
    ("Lines along the axes", &[(OptionKey::SparsePattern, 0.), (OptionKey::InfillDirection, 0.)], |_| {}),
    ("No top layers", &[(OptionKey::TopLayers, 0.)], |_| {}),
    ("No hops", &[(OptionKey::HopHeight, 0.)], |_| {}),
    ("No walls", &[(OptionKey::Walls, 0.)], |_| {}),
    ("Walls that ignore overhangs", &[(OptionKey::OverhangWalls, 0.)], |_| {}),
    ("Slices with every corner", &[(OptionKey::SliceClosingRadius, 0.), (OptionKey::WallResolution, 0.)], |_| {}),
    ("No default acceleration", &[(OptionKey::DefaultAccel, 0.)], |_| {}),
    ("Seams near the nozzle", &[(OptionKey::WallSeam, 1.), (OptionKey::SeamsAvoidOverhangs, 1.)], |_| {}),
    ("Seams at the back", &[(OptionKey::WallSeam, 2.)], |_| {}),
    ("Random seams", &[(OptionKey::WallSeam, 3.)], |_| {}),
    ("Seams away from overhangs", &[(OptionKey::SeamsAvoidOverhangs, 1.)], |_| {}),
    ("Partial vertical shells", &[], |o| o.planning.vertical_shell = VerticalShell::Partial),
    ("No vertical shells", &[], |o| o.planning.vertical_shell = VerticalShell::Disabled),
    ("No vertical shells and no infill", &[(OptionKey::Infill, 0.)], |o| {
        o.planning.vertical_shell = VerticalShell::Disabled;
    }),
    ("Floating shells not detected", &[], |o| o.planning.detect_floating_vertical_shell = false),
    ("Partial vertical shells, not detected", &[], |o| {
        o.planning.vertical_shell = VerticalShell::Partial;
        o.planning.detect_floating_vertical_shell = false;
    }),
    (
        "Thick bridges",
        &[(OptionKey::ThickBridges, 1.), (OptionKey::BridgeFlow, 0.9), (OptionKey::BridgeAngle, 30.)],
        |_| {},
    ),
];

/// These options with those of one of `STARTS`.
fn start(resolved: &Resolved, name: &str) -> Result<PrintOptions> {
    let (_, edits, switch) = STARTS.iter().find(|start| start.0 == name).ok_or(format!("No start {name}"))?;
    let mut options = resolved.options;
    edits.iter().for_each(|&(key, value)| key.set(&mut options, value));
    switch(&mut options);
    Ok(options)
}

/// One use of a stage: its name, which of the plan's stages with that name it is, and the layer.
type Place = (&'static str, usize, Option<usize>);

/// What every stage did for one report.
struct Trace {
    report: Report,
    listing: Fingerprint,
    stages: BTreeMap<Place, Event>,
}

impl Trace {
    /// Nodes have other numbers in every plan, but always the same order.
    fn of(report: Report) -> Self {
        let mut nodes: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        for event in report.run.events.values() {
            nodes.entry(event.node.name).or_default().push(event.node.id);
        }
        for ids in nodes.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        let stages = report.run.events.iter().map(|(address, event)| {
            let (name, id) = (event.node.name, address.node);
            let nth = nodes[name].binary_search(&id).expect("the node has an event");
            ((name, nth, address.layer.map(|layer| layer.0)), event.clone())
        });
        let stages = stages.collect();
        Self { listing: Fingerprint::of(&report.gcode.as_str()), stages, report }
    }

    /// Where the listing, the use of a stage, its settings and input or its output differ.
    fn difference(&self, other: &Self) -> Option<String> {
        let show = |place: &Place| match place {
            (name, _, Some(layer)) => format!("{name}, layer {layer}"),
            (name, _, None) => (*name).to_owned(),
        };
        let same = |place: &Place| {
            let of = |trace: &Self| trace.stages.get(place).map(|e| (e.key, e.input, e.output));
            of(self) == of(other)
        };
        let mut places = self.stages.keys().chain(other.stages.keys());
        let stage = places.find(|place| !same(place)).map(show);
        stage.or((self.listing != other.listing).then(|| "listing".to_owned()))
    }

    fn is_native(&self) -> bool {
        self.report.plan.branches.iter().all(Branch::is_native)
    }

    fn digest(&self) -> Fingerprint {
        let stages: Vec<_> = self.stages.iter().map(|(p, e)| (p, e.key, e.output)).collect();
        Fingerprint::of(&(self.listing, stages))
    }

    fn ran(&self) -> impl Iterator<Item = (&Place, &Event)> {
        self.stages.iter().filter(|(_, event)| event.action != Action::Reused)
    }

    /// The runs that gave another output than before.
    fn new_outputs(&self, before: &Self) -> HashSet<Address> {
        let new = |(place, event): &(&Place, &Event)| {
            before.stages.get(place).is_none_or(|old| old.output != event.output)
        };
        let run = |(place, event): (&Place, &Event)| event.node.address(place.2.map(LayerId));
        self.stages.iter().filter(new).map(run).collect()
    }

    /// Whether a stage before a run gave another output than before.
    fn fed<'a>(&'a self, new: &'a HashSet<Address>) -> impl FnMut(&Place, &Event) -> bool + 'a {
        let mut behind = Behind::new(&self.report.run, |any, other| *any |= other);
        move |place, event| {
            let layer = place.2.map(LayerId);
            behind.sources(&event.node, layer, &|_, run| new.contains(&run))
        }
    }

    /// Runs that gave what they gave before, by their cause: another output of a stage before
    /// them, or else settings.
    fn needless(&self, before: &Self) -> [Vec<&Place>; 2] {
        let new = self.new_outputs(before);
        let mut fed = self.fed(&new);
        let mut out = [Vec::new(), Vec::new()];
        for (place, event) in self.ran() {
            if !new.contains(&event.node.address(place.2.map(LayerId))) {
                let settings = !fed(place, event) || before.stages[place].input == event.input;
                out[usize::from(settings)].push(place);
            }
        }
        out
    }

    /// Runs without another output of a stage before them that do not name the setting among
    /// those that they read.
    fn undeclared(&self, before: &Self, key: OptionKey) -> Vec<&Place> {
        let new = self.new_outputs(before);
        let named = |trace: &Self, place: &Place| {
            let (report, node) = (&trace.report, &trace.stages[place].node);
            let read = |layer| report.setting_inputs(node, LayerId(layer)).numeric.contains(&key);
            place.2.map_or_else(|| names(&report.plan, node, key), read)
        };
        let mut fed = self.fed(&new);
        let silent = |&(place, event): &(&Place, &Event)| {
            !fed(place, event)
                && before.stages.contains_key(place)
                && !named(self, place)
                && !named(before, place)
        };
        self.ran().filter(silent).map(|(place, _)| place).collect()
    }

    /// The stages of these nodes that ran.
    fn ran_of(&self, nodes: &HashSet<u64>) -> Vec<&Place> {
        let ran = self.ran().filter(|(_, event)| nodes.contains(&event.node.id));
        ran.map(|(place, _)| place).collect()
    }
}

/// Names, each with how often it occurs.
fn list<'a>(places: impl IntoIterator<Item = &'a Place>) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    places.into_iter().for_each(|(name, ..)| *counts.entry(name).or_default() += 1);
    let one = |(name, n): (&str, usize)| if n > 1 { format!("{name} ×{n}") } else { name.into() };
    counts.into_iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Whether the plan names a setting among those that a stage reads, on the first layer or
/// the others.
fn names(plan: &Plan, node: &Node, key: OptionKey) -> bool {
    [0, 1].into_iter().any(|l| plan.setting_inputs(node, LayerId(l)).numeric.contains(&key))
}

/// The stages that make the paths of each part, wherever it stands: Studio's algorithms and
/// all that they read.
fn object_stages(plan: &Plan) -> HashSet<u64> {
    let mut out = HashSet::new();
    let mut open: Vec<&Node> = Vec::new();
    open.extend(plan.branches.iter().flat_map(|b| &b.studio_stages).map(|node| &**node));
    while let Some(node) = open.pop() {
        if out.insert(node.id) {
            open.extend(node.inputs.iter().map(|node| &**node));
        }
    }
    out
}

/// A slice after an edit, and the same without what was left from before.
struct Warm {
    what: String,
    trace: Trace,
    time: Duration,
    cold: Trace,
}

impl Warm {
    /// The part of the work that was done again, by the times of the cold slice.
    fn share(&self) -> f64 {
        let all: Duration = self.cold.stages.values().map(|event| event.elapsed).sum();
        let ran = self.trace.ran().filter_map(|(place, _)| self.cold.stages.get(place));
        let ran: Duration = ran.map(|event| event.elapsed).sum();
        ran.as_secs_f64() / all.as_secs_f64().max(f64::MIN_POSITIVE)
    }
}

fn one_by_one(resolved: &Resolved) -> bool {
    resolved.options.planning.sequence == Sequence::ByObject
}

/// The part and a small box in a corner of the bed, if there is room. The part stays.
fn with_box(plate: &Plate) -> Result<Option<Plate>> {
    let part = &plate.objects()[0];
    let mut two = plate.clone();
    let small = two.add("box", Mesh::cuboid([0.; 3], [12., 12., 5.])).ok_or("Empty mesh")?;
    let corner = plate.bed_size.map(|size| f64::from(size) - 25.);
    for (id, offset) in [(small, [corner[0], corner[1], 0.]), (part.id, part.offset)] {
        two.get_mut(id).expect("the part is on the plate").offset = offset;
    }
    let [right, back, _] = part.world_bounds().max.map(|mm| f64::from(mm) + 5.);
    Ok((right <= corner[0] || back <= corner[1]).then_some(two))
}

/// What to print of a case. None if there is no room.
fn parts(resolved: &Resolved, plate: Plate) -> Result<Option<Plate>> {
    if one_by_one(resolved) { with_box(&plate) } else { Ok(Some(plate)) }
}

struct Case<'a> {
    name: &'a str,
    resolved: &'a Resolved,
    /// The one of `STARTS` before each edit.
    from: &'a str,
    start: PrintOptions,
    engine: Slicer,
    broken: Vec<String>,
    /// Stages for the whole plate or an object that ran without another output.
    whole: BTreeSet<&'static str>,
}

impl Case<'_> {
    fn broke(&mut self, what: &str) {
        println!("    BROKEN: {what}");
        self.broken.push(format!("{} · {what}", self.name));
    }

    fn expect_same(&mut self, what: &str, a: &Trace, b: &Trace) {
        if let Some(place) = a.difference(b) {
            self.broke(&format!("{what} differs: {place}"));
        }
    }

    fn cold(&self, plate: &Plate, options: &PrintOptions) -> Result<Trace> {
        slice(&Slicer::default(), plate, self.resolved, options).map(Trace::of)
    }

    /// Other threads and another process.
    fn repeat(&mut self, corpus: &Path, plate: &Plate, first: &Trace) -> Result<()> {
        for threads in [1, 3] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
            let slice = || self.cold(plate, &self.start);
            let other = pool.map_err(|e| e.to_string())?.install(slice)?;
            self.expect_same(&format!("a slice with {threads} threads"), first, &other);
        }
        let program = env::current_exe().map_err(|e| e.to_string())?;
        let mut other = Command::new(program);
        other.arg(corpus).args(one_by_one(self.resolved).then_some("--by-object"));
        let other = other.args(["--digest", self.name, "--from", self.from]).output();
        let other = other.map_err(|e| e.to_string())?;
        if String::from_utf8_lossy(&other.stdout).trim() != first.digest().to_string() {
            self.broke("a slice in another process differs");
        }
        Ok(())
    }

    fn edit(&mut self, what: String, plate: &Plate, options: &PrintOptions) -> Result<Warm> {
        let cold = self.cold(plate, options)?;
        self.warm(what, plate, options, cold)
    }

    /// Slices with what is left from before the edit, and compares it with a cold slice.
    fn warm(&mut self, what: String, plate: &Plate, options: &PrintOptions, cold: Trace) -> Result<Warm> {
        let start = Instant::now();
        let report = slice(&self.engine, plate, self.resolved, options)?;
        let time = start.elapsed();
        let trace = Trace::of(report);
        self.expect_same(&format!("{what}: a cold slice"), &trace, &cold);
        Ok(Warm { what, trace, time, cold })
    }

    /// Prints a row of the table. `key` is the setting that was edited, if it was one. Meshes
    /// and places have no stages of their own, so what reads them has a new input.
    fn row(&mut self, before: &Trace, warm: &Warm, key: Option<OptionKey>) {
        let [mut fine, by_settings] = warm.trace.needless(before);
        let plan = &warm.trace.report.plan;
        let read = |place: &&Place| {
            let node = &warm.trace.stages[*place].node;
            key.is_none_or(|key| {
                // The edit can switch off what a stage reads.
                let before = || names(&before.report.plan, &before.stages[*place].node, key);
                let declared = names(plan, node, key) || before();
                declared && (place.2.is_none() || may_repeat(place.0, key))
            })
        };
        let (read, unread): (Vec<&Place>, Vec<_>) = by_settings.into_iter().partition(read);
        fine.extend(read);
        let (layers, whole): (Vec<&Place>, Vec<_>) =
            fine.into_iter().partition(|place| place.2.is_some());
        self.whole.extend(whole.iter().map(|place| place.0));
        println!(
            "  {:<30} {:>5} of {:<5} {:>3.0}% {:>5} ms {:>5}   {}",
            warm.what,
            warm.trace.ran().count(),
            warm.trace.stages.len(),
            100. * warm.share(),
            warm.time.as_millis(),
            layers.len(),
            list(whole)
        );
        let same = |(place, event): &(&Place, &Event)| {
            before.stages.get(place).is_some_and(|old| old.key == event.key)
        };
        let lost = list(warm.trace.ran().filter(same).map(|(place, _)| place));
        if !lost.is_empty() {
            self.broke(&format!("{}: the cache has lost {lost}", warm.what));
        }
        if !unread.is_empty() {
            let stages = list(unread);
            self.broke(&format!("{}: ran because of settings they do not read: {stages}", warm.what));
        }
        let undeclared = key.map_or_else(Vec::new, |key| warm.trace.undeclared(before, key));
        if !undeclared.is_empty() {
            let stages = list(undeclared);
            self.broke(&format!("{}: do not name the setting that they read: {stages}", warm.what));
        }
    }

    /// Back to where everything is known.
    fn undo(&mut self, what: &str, plate: &Plate, first: &Trace) -> Result<()> {
        let undone = Trace::of(slice(&self.engine, plate, self.resolved, &self.start)?);
        self.expect_same(&format!("{what}, undone,"), &undone, first);
        let ran = list(undone.ran().map(|(place, _)| place));
        if !ran.is_empty() {
            self.broke(&format!("{what}: undoing it ran {ran}"));
        }
        Ok(())
    }

    fn settings(&mut self, plate: &Plate, first: &Trace) -> Result<()> {
        for (key, factor) in EDITS {
            let (what, options) = self.edited(key, factor)?;
            let warm = self.edit(what, plate, &options)?;
            self.row(first, &warm, Some(key));
            self.undo(&warm.what, plate, first)?;
        }
        for (what, switch) in SWITCHES {
            let mut options = self.start;
            switch(&mut options);
            if options.planning != self.start.planning {
                let warm = self.edit(what.into(), plate, &options)?;
                self.row(first, &warm, None);
                self.undo(what, plate, first)?;
            }
        }
        Ok(())
    }

    fn edited(&self, key: OptionKey, factor: f32) -> Result<(String, PrintOptions)> {
        let mut options = self.start;
        let from = key.get(&options);
        key.set(&mut options, if from == 0. { factor } else { from * factor });
        let to = key.get(&options);
        if to == from {
            return Err(format!("{key:?} stays {from}"));
        }
        Ok((format!("{key:?} {from} → {to}"), options))
    }

    /// An edit of a speed and its undo with the cache of the app. `TOO_LARGE` decides whether that
    /// may run anything, and not the size of the results: a smaller cache or larger results are
    /// what this has to notice.
    fn in_the_app(&mut self, plate: &Plate) -> Result<()> {
        let (key, factor) = EDITS[0];
        let (what, edited) = self.edited(key, factor)?;
        let (resolved, start) = (self.resolved, self.start);
        let run = |engine: &Slicer, options| slice(engine, plate, resolved, options);
        let app = Slicer::default();
        let first = Trace::of(run(&app, &start)?);
        run(&app, &edited)?;
        let kept = app.engine.cached_bytes();
        let undone = Trace::of(run(&app, &start)?);
        self.expect_same(&format!("{what}, undone in the app,"), &undone, &first);
        let ran = list(undone.ran().map(|(place, _)| place));
        let needs = if ran.is_empty() {
            kept
        } else {
            let roomy = Slicer::with_cache_budget(CACHE_BYTES);
            run(&roomy, &start)?;
            run(&roomy, &edited)?;
            roomy.engine.cached_bytes()
        };
        let [needs, room] = [needs, DEFAULT_CACHE_BYTES].map(|bytes| bytes.div_ceil(1 << 20));
        let (runs, all) = (undone.ran().count(), undone.stages.len());
        let sizes = format!("needs {needs} of the {room} MiB in the app");
        println!("  {what} {sizes}. Undoing it there runs {runs} of {all}");
        match (ran.is_empty(), TOO_LARGE.contains(&self.name)) {
            (false, false) => self.broke(&format!("{what} {sizes}, where undoing it ran {ran}")),
            (true, true) => self.broke(&format!("{what} {sizes}, so the part is not TOO_LARGE")),
            _ => {}
        }
        Ok(())
    }

    /// Each setting from each of `STARTS`, to another value and to zero.
    fn every_setting(&mut self, plate: &Plate, from: Option<&str>) -> Result<()> {
        for (label, ..) in STARTS.into_iter().filter(|start| from.is_none_or(|from| from == start.0)) {
            self.start = start(self.resolved, label)?;
            println!(" {label}");
            let first = Trace::of(slice(&self.engine, plate, self.resolved, &self.start)?);
            for key in OptionKey::ALL {
                let from = key.get(&self.start);
                let zero = (!WIDTHS.contains(&key)).then_some(0.);
                let other = if from == 0. { 1. } else { 0.6 * from };
                for value in [Some(other), zero].into_iter().flatten() {
                    let mut options = self.start;
                    key.set(&mut options, value);
                    let to = key.get(&options);
                    if to == from {
                        continue;
                    }
                    // Some values are not possible, others leave Studio's algorithms.
                    let cold = self.cold(plate, &options).ok().filter(Trace::is_native);
                    let Some(cold) = cold else { continue };
                    let what = format!("{key:?} {from} → {to}");
                    let runs = cold.stages.len();
                    if runs > TOO_MANY_RUNS {
                        println!("  {what:<30} not checked, the cache has no room for {runs} runs");
                        continue;
                    }
                    let warm = self.warm(what, plate, &options, cold)?;
                    self.row(&first, &warm, Some(key));
                    self.undo(&warm.what, plate, &first)?;
                }
            }
        }
        Ok(())
    }

    /// A box in the middle of the part, through a tenth of its height.
    fn mesh(&mut self, plate: &Plate, first: &Trace) -> Result<()> {
        let part = &plate.objects()[0];
        let (center, size) = (part.local_bounds.center(), part.size());
        let corner = |side: f32| [0, 1, 2].map(|i| center[i] + side * size[i] / 20.);
        let boss = Mesh::cuboid(corner(-1.), corner(1.));
        let mut mesh = Mesh::clone(&part.mesh);
        for &[a, b, c] in boss.positions.as_chunks().0 {
            mesh.push_triangle(a, b, c);
        }
        let mut edited = Plate::default();
        self.resolved.update_plate(&mut edited);
        edited.add(part.name.clone(), mesh).ok_or("Empty mesh")?;
        let edited = parts(self.resolved, edited)?.ok_or("The box moved the part")?;
        let warm = self.edit("A box inside the part".into(), &edited, &{ self.start })?;
        self.row(first, &warm, None);
        self.undo(&warm.what, plate, first)
    }

    /// The part and a small box in a corner of the bed. The part moves.
    fn placement(&mut self, plate: &Plate) -> Result<()> {
        let two = if one_by_one(self.resolved) { Some(plate.clone()) } else { with_box(plate)? };
        let Some(two) = two else {
            println!("  No room for a second part");
            return Ok(());
        };
        let mut moved = two.clone();
        let part = moved.get_mut(plate.objects()[0].id).expect("the part is on the plate");
        part.offset[0] -= 3.7;
        part.offset[1] += 2.3;
        let start = self.start;
        let before = Trace::of(slice(&self.engine, &two, self.resolved, &start)?);
        let warm = self.edit("One of two parts moved".into(), &moved, &start)?;
        self.row(&before, &warm, None);
        let stages = object_stages(&warm.trace.report.plan);
        if stages.is_empty() {
            self.broke("Studio's algorithms do not make the paths");
        }
        let ran = list(warm.trace.ran_of(&stages));
        if !ran.is_empty() {
            self.broke(&format!("{}: ran {ran}", warm.what));
        }
        self.undo(&warm.what, &two, &before)
    }
}

/// The digest of a case, for a process that compares it with its own.
pub fn digest(resolved: &Resolved, case: &Path, from: Option<&str>) -> Result<Fingerprint> {
    let options = start(resolved, from.unwrap_or(STANDARD))?;
    let plate = parts(resolved, plate(resolved, case)?)?.ok_or("No room for a second part")?;
    let report = slice(&Slicer::default(), &plate, resolved, &options)?;
    Ok(Trace::of(report).digest())
}

/// What to check for each part.
#[derive(Clone, Copy, PartialEq)]
pub enum Extent {
    Promises,
    EverySetting,
    Undo,
}

pub fn check(
    corpus: &Path,
    resolved: &Resolved,
    cases: &[PathBuf],
    extent: Extent,
    from: Option<&str>,
) -> Result<()> {
    let label = from.unwrap_or(STANDARD);
    let options = start(resolved, label)?;
    let mut broken = Vec::new();
    let mut whole = BTreeSet::new();
    if extent != Extent::Undo {
        println!("After each edit: the runs of stages that were not reused, their part of the work,");
        println!("the time, runs for one layer that gave no other output than before the edit, and");
        println!("the names of such stages for whole objects and plates.\n");
    }
    for path in cases {
        let Some(plate) = parts(resolved, plate(resolved, path)?)? else {
            println!("{} · no room for a second part", name(path)?);
            continue;
        };
        let mut case = Case {
            name: name(path)?,
            resolved,
            from: label,
            start: options,
            engine: Slicer::with_cache_budget(CACHE_BYTES),
            broken: Vec::new(),
            whole: BTreeSet::new(),
        };
        if extent == Extent::Undo {
            println!("{}", case.name);
            case.in_the_app(&plate)?;
            broken.append(&mut case.broken);
            continue;
        }
        let start = Instant::now();
        let first = Trace::of(slice(&case.engine, &plate, resolved, &options)?);
        let (stages, time) = (first.stages.len(), start.elapsed().as_millis());
        println!("{} · {stages} stage runs · {time} ms cold", case.name);
        if extent == Extent::EverySetting {
            case.every_setting(&plate, from)?;
        } else {
            case.repeat(corpus, &plate, &first)?;
            case.settings(&plate, &first)?;
            case.mesh(&plate, &first)?;
            case.placement(&plate)?;
            case.in_the_app(&plate)?;
        }
        broken.append(&mut case.broken);
        whole.append(&mut case.whole);
    }
    if extent != Extent::Undo {
        let whole = whole.into_iter().collect::<Vec<_>>().join(", ");
        println!("\nStages of whole objects and plates that ran without another output: {whole}");
    }
    println!("{} cases, {} broken promises", cases.len(), broken.len());
    broken.iter().for_each(|what| println!("{what}"));
    if cases.is_empty() || !broken.is_empty() {
        return Err("The graph does not keep its promises".into());
    }
    Ok(())
}
