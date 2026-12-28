//! Which edited settings are behind the outputs of a preview that differ from those of the one
//! before it.
use super::{digest, node, setting_name, views};
use profiles::{OptionKey, PrintOptions};
use slicer::{Address, Branch, Fingerprint, LayerId, Node, Report, SettingInputs, StageView, Switch};
use std::collections::{BTreeMap, HashMap, HashSet};
use viewport::Feature;

#[cfg(test)]
mod tests;

/// Edited settings that runs behind an output read, and the first stage that ran on something
/// new without one of them. Others are the mesh, for example.
#[derive(Clone, Debug, Default, PartialEq)]
struct Cause {
    /// One bit for each of `OptionKey::ALL`, then one for each of `Switch::ALL`.
    edited: u128,
    stage: Option<(u64, &'static str)>,
}

impl Cause {
    fn join(&mut self, other: &Self) {
        self.edited |= other.edited;
        // By their numbers, inputs come before what reads them.
        self.stage = self.stage.into_iter().chain(other.stage).min();
    }
}

/// An output that both previews can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Place {
    Feature(mesh::ObjectId, usize),
    /// A stage for an object. Another stage before it can have its name.
    Stage(mesh::ObjectId, &'static str, usize),
    /// A stage for the plate, for the layers of this object if each is printed by itself.
    Plate(Option<mesh::ObjectId>, &'static str, usize),
}

impl Place {
    /// The same stage of the plate, for the layers of an object or for those of the plate.
    pub fn for_layers_of(self, object: Option<mesh::ObjectId>) -> Self {
        match self {
            Self::Plate(_, name, nth) => Self::Plate(object, name, nth),
            other => other,
        }
    }

    /// Where the difference from the output of another preview belongs, if it is the same one.
    /// Only one of the two previews can print each object by itself.
    pub fn compared(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Plate(None, ..), Self::Plate(Some(_), ..)) => (self == other.for_layers_of(None)).then_some(other),
            (Self::Plate(Some(_), ..), Self::Plate(None, ..)) => (other == self.for_layers_of(None)).then_some(self),
            _ => (self == other).then_some(self),
        }
    }
}

type Outputs = HashMap<(Place, LayerId), Cause>;

/// Of all outputs that differ.
#[derive(Default)]
pub(super) struct Causes {
    outputs: Outputs,
    /// If only one of the two previews is in Studio's order.
    order: Option<String>,
}

/// The names of a cause.
pub(super) struct Names {
    pub settings: Option<String>,
    /// What else has changed.
    pub other: Option<String>,
    pub of_order: bool,
}

/// The stages of a preview by their numbers, each with the objects that it reads.
struct Stages<'a> {
    report: &'a Report,
    nodes: BTreeMap<u64, &'a Node>,
    objects: HashMap<u64, Vec<mesh::ObjectId>>,
}

/// A run without the numbers of its preview. A key covers its algorithm, settings and input.
type Run<'a> = (&'a [mesh::ObjectId], Option<LayerId>, Fingerprint);

impl<'a> Stages<'a> {
    fn new(report: &'a Report) -> Self {
        let mut nodes = BTreeMap::new();
        let mut open: Vec<&Node> = report.run.events.values().map(|e| &*e.node).collect();
        while let Some(node) = open.pop() {
            if nodes.insert(node.id, node).is_none() {
                open.extend(node.inputs.iter().map(|input| &**input));
            }
        }
        let cuts = report.plan.branches.iter().map(|b| (b.cut.node.id, vec![b.id]));
        let mut objects: HashMap<u64, Vec<mesh::ObjectId>> = cuts.collect();
        for (&id, node) in &nodes {
            let mut all: Vec<_> = node.inputs.iter().flat_map(|input| objects[&input.id].clone()).collect();
            all.sort_unstable();
            all.dedup();
            objects.entry(id).or_insert(all);
        }
        Self { report, nodes, objects }
    }

    fn run(&self, at: Address, key: Fingerprint) -> Run<'_> {
        (&self.objects[&at.node], at.layer, key)
    }

    fn runs(&self) -> HashSet<Run<'_>> {
        self.report.run.events.iter().map(|(&at, event)| self.run(at, event.key)).collect()
    }
}

/// None for runs that the other preview has, too, and for those of other objects.
type Found = Option<Cause>;
type Behind<'a> = slicer::Behind<'a, slicer::Estimate, Found>;

fn join(all: &mut Found, other: &Found) {
    #[cfg(test)]
    tests::JOINS.set(tests::JOINS.get() + 1);
    if let Some(other) = other {
        all.get_or_insert_default().join(other);
    }
}

/// Goes back from an output of one object, or of the plate, through the runs that the other
/// preview does not have.
struct Trace<'a> {
    stages: &'a Stages<'a>,
    others: &'a HashSet<Run<'a>>,
    object: Option<mesh::ObjectId>,
    edited: u128,
}

impl Trace<'_> {
    fn output(&self, behind: &mut Behind, node: &Node, layer: LayerId) -> Cause {
        let own = [Some(layer), None].map(|layer| node.address(layer));
        let ask = |behind: &mut Behind, at| self.run(behind, at);
        // Projections have no runs.
        let made = own.into_iter().find(|at| self.stages.report.run.events.contains_key(at));
        let found = match made {
            Some(at) => behind.run(at, &ask),
            None => behind.sources(node, Some(layer), &ask),
        };
        found.unwrap_or_default()
    }

    /// Some stages do not run by the layers that they have results for.
    fn result(&self, behind: &mut Behind, view: &StageView, layer: LayerId) -> Cause {
        let at = view.address(&self.stages.report.run, layer);
        at.and_then(|at| behind.run(at, &|behind, at| self.run(behind, at))).unwrap_or_default()
    }

    fn run(&self, behind: &mut Behind, at: Address) -> Found {
        let (node, edited) = self.new_run(at)?;
        let sources = behind.sources(node, at.layer, &|behind, at| self.run(behind, at));
        let first = edited == 0 && sources.is_none();
        let mut cause = Cause { edited, stage: first.then_some((node.id, node.name)) };
        cause.join(&sources.unwrap_or_default());
        Some(cause)
    }

    /// The stage of a run that the other preview does not have, and which edited settings it
    /// reads.
    fn new_run(&self, at: Address) -> Option<(&Node, u128)> {
        let Stages { report, nodes, objects } = self.stages;
        let (node, event) = (nodes[&at.node], &report.run.events[&at]);
        let owners = &objects[&at.node];
        let foreign = !owners.is_empty() && self.object.is_some_and(|own| !owners.contains(&own));
        if foreign || self.others.contains(&self.stages.run(at, event.key)) {
            return None;
        }
        let layers = at.layer.map_or_else(|| vec![LayerId(0), LayerId(1)], |layer| vec![layer]);
        let read = layers.iter().fold(0, |all, &layer| all | bits(&report.setting_inputs(node, layer)));
        Some((node, self.edited & read))
    }
}

fn bit(key: OptionKey) -> u128 {
    const { assert!(OptionKey::ALL.len() + Switch::ALL.len() <= 128) };
    let place = OptionKey::ALL.iter().position(|&other| other == key);
    1 << place.expect("a setting that is not in the list")
}

fn bit_of_switch(switch: Switch) -> u128 {
    let place = Switch::ALL.iter().position(|&other| other == switch);
    1 << (OptionKey::ALL.len() + place.expect("a switch that is not in the list"))
}

fn bits(read: &SettingInputs) -> u128 {
    let numbers = read.numeric.iter().map(|&key| bit(key));
    let switches = read.switches.iter().map(|&switch| bit_of_switch(switch));
    numbers.chain(switches).fold(0, |all, one| all | one)
}

fn edits(before: &PrintOptions, now: &PrintOptions) -> u128 {
    let numbers = OptionKey::ALL.into_iter().filter(|key| key.get(before) != key.get(now)).map(bit);
    let differs = |switch: &Switch| switch.value(&before.planning) != switch.value(&now.planning);
    let switches = Switch::ALL.into_iter().filter(differs).map(bit_of_switch);
    numbers.chain(switches).fold(0, |all, one| all | one)
}

impl Causes {
    pub fn new(before: &Report, now: &Report) -> Self {
        let mut outputs = Outputs::new();
        let previews = [before, now].map(Stages::new);
        let runs = previews.each_ref().map(Stages::runs);
        let trace = |i: usize, object, edited| Trace {
            stages: &previews[i],
            others: &runs[1 - i],
            object,
            edited,
        };
        let reports = [before, now];
        // The results of stages that differ.
        let results = |traces: &[Trace; 2], behind: &mut [Behind; 2], object: Option<_>, count| {
            let all = reports.map(|r| views(r, object));
            let mut found = Vec::new();
            let pairs = all[1].iter().flat_map(|&(place, view)| {
                all[0].iter().filter_map(move |&(other, old)| Some((place.compared(other)?, old, view)))
            });
            for (place, old, view) in pairs {
                for id in (0..count).map(LayerId) {
                    if old.digest(&before.run, id) != view.digest(&now.run, id) {
                        let mut cause = traces[0].result(&mut behind[0], old, id);
                        cause.join(&traces[1].result(&mut behind[1], view, id));
                        found.push(((place, id), cause));
                    }
                }
            }
            found
        };
        let mut of_plate = 0;
        for branch in &now.plan.branches {
            let Some(old) = before.plan.branches.iter().find(|b| b.id == branch.id) else { continue };
            let edited = edits(&before.options(old), &now.options(branch));
            of_plate |= edited;
            let traces = [0, 1].map(|i| trace(i, Some(branch.id), edited));
            let mut behind = reports.map(|r| Behind::new(&r.run, join));
            let layers = [(before, old), (now, branch)].map(|(r, b)| r.run.output(&b.cut).unwrap().layers.len());
            let count = layers[0].min(layers[1]);
            outputs.extend(results(&traces, &mut behind, Some(branch.id), count));
            for f in Feature::ALL {
                for id in (0..count).map(LayerId) {
                    if digest(before, old, f, id) != digest(now, branch, f, id) {
                        // A stage that an edit turns off is only in the first preview.
                        let mut cause = traces[0].output(&mut behind[0], maker(old, f), id);
                        cause.join(&traces[1].output(&mut behind[1], maker(branch, f), id));
                        outputs.insert((Place::Feature(branch.id, f as usize), id), cause);
                    }
                }
            }
        }
        let traces = [0, 1].map(|i| trace(i, None, of_plate));
        let mut behind = reports.map(|r| Behind::new(&r.run, join));
        let count = before.layers.len().min(now.layers.len());
        outputs.extend(results(&traces, &mut behind, None, count));
        let reason = |r: &Report| r.plan.obstacle.map_or("", |o| o.reason);
        let order = (before.plan.studio.is_some() != now.plan.studio.is_some()).then(|| {
            match (reason(before), reason(now)) {
                ("", "") => "Studio's path order".into(),
                ("", now) => format!("Studio's path order ({now})"),
                (before, _) => format!("Studio's path order (was: {before})"),
            }
        });
        Self { outputs, order }
    }

    pub fn names(&self, place: Place, id: LayerId) -> Names {
        let Cause { edited, stage } = self.outputs.get(&(place, id)).cloned().unwrap_or_default();
        let numbers = OptionKey::ALL.into_iter().filter(|&key| edited & bit(key) != 0).map(setting_name);
        let switches = Switch::ALL.into_iter().filter(|&switch| edited & bit_of_switch(switch) != 0);
        let names: Vec<_> = numbers.chain(switches.map(|switch| switch.label().into())).collect();
        let settings = match names.len() {
            0 => None,
            1..=3 => Some(names.join(", ")),
            // Another profile can edit most of them.
            n => Some(format!("{} and {} more", names[..2].join(", "), n - 2)),
        };
        let other = stage.map(|(_, name)| self.order.clone().unwrap_or_else(|| name.into()));
        Names { settings, other, of_order: self.order.is_some() }
    }
}

/// The stage or projection that has the output.
fn maker(b: &Branch, f: Feature) -> &Node {
    match f {
        Feature::Walls => &b.walls.node,
        _ => f.regions(b).map_or_else(|| node(b, f), |p| &p.node),
    }
}
