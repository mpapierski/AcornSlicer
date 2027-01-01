//! Which edited settings are behind the outputs of a preview that differ from those of the one
//! before it, and behind the runs that the one before it did not have.
use super::outputs::{Output, Place, layers_of, node, outputs};
use super::cards::setting_name;
use super::sources::compares_all;
use profiles::{OptionKey, PrintOptions};
use slicer::{Address, Fingerprint, LayerId, Node, Report, SettingInputs, Switch};
use std::cell::RefCell;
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

type Outputs = HashMap<(Place, LayerId), Cause>;

/// Of all outputs that differ or come from a new run.
#[derive(Default)]
pub(super) struct Causes {
    outputs: Outputs,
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
    /// The edited settings that all runs behind a run read, as far as those are new.
    all: RefCell<Behind<'a>>,
}

impl<'a> Trace<'a> {
    fn new(
        stages: &'a Stages<'a>,
        others: &'a HashSet<Run<'a>>,
        object: Option<mesh::ObjectId>,
        edited: u128,
    ) -> Self {
        Self { stages, others, object, edited, all: RefCell::new(Behind::new(&stages.report.run, join)) }
    }

    /// Why an output is another one or comes from a new run.
    fn output(&self, behind: &mut Behind<'a>, output: Output, layer: LayerId) -> Cause {
        let found = match output {
            // Projections have no runs.
            Output::Feature(b, f) => {
                let mut found = self.of(behind, node(b, f), layer);
                if f == Feature::Footprint {
                    // The viewport draws the one that the later stages get.
                    join(&mut found, &self.of(behind, &b.footprint.node, layer));
                }
                found
            }
            _ => {
                let at = output.address(self.stages.report, layer);
                at.and_then(|at| behind.run(at, &|behind, at| self.run(behind, at)).or_else(|| self.moved(at)))
            }
        };
        found.unwrap_or_default()
    }

    /// Of a layer of a stage or of a projection.
    fn of(&self, behind: &mut Behind<'a>, node: &Node, layer: LayerId) -> Found {
        let ask = |behind: &mut Behind<'a>, at| self.run(behind, at);
        let own = [Some(layer), None].map(|layer| node.address(layer));
        match own.into_iter().find(|at| self.stages.report.run.events.contains_key(at)) {
            Some(at) => behind.run(at, &ask),
            None => behind.sources(node, Some(layer), &ask),
        }
    }

    fn run(&self, behind: &mut Behind<'a>, at: Address) -> Found {
        let (node, edited) = self.new_run(at)?;
        let sources = behind.sources(node, at.layer, &|behind, at| self.run(behind, at));
        let mut cause = Cause { edited, stage: None };
        match sources {
            Some(sources) => cause.join(&sources),
            None if edited == 0 => match self.moved(at) {
                Some(moved) => cause = moved,
                None => cause.stage = Some((node.id, node.name)),
            },
            None => {}
        }
        Some(cause)
    }

    /// A run can read what another stage gave in the other preview. Without a slowdown, for
    /// example, the speeds for cooling are those of the paths. Then none of its sources is new,
    /// and the settings are those of new runs further back.
    fn moved(&self, at: Address) -> Found {
        fn settings<'a>(trace: &Trace<'a>, behind: &mut Behind<'a>, at: Address) -> Found {
            let edited = trace.new_run(at).map_or(0, |(_, edited)| edited);
            let mut found = (edited != 0).then_some(Cause { edited, stage: None });
            let node = trace.stages.nodes[&at.node];
            join(&mut found, &behind.sources(node, at.layer, &|behind, at| settings(trace, behind, at)));
            found
        }
        self.all.borrow_mut().run(at, &|behind, at| settings(self, behind, at))
    }

    /// Whether the other preview does not have a run, which is not only for other objects.
    fn is_new(&self, at: Address) -> bool {
        let owners = &self.stages.objects[&at.node];
        let foreign = !owners.is_empty() && self.object.is_some_and(|own| !owners.contains(&own));
        !foreign && !self.others.contains(&self.stages.run(at, self.stages.report.run.events[&at].key))
    }

    /// The stage of a run that the other preview does not have, and which edited settings it
    /// reads.
    fn new_run(&self, at: Address) -> Option<(&Node, u128)> {
        if !self.is_new(at) {
            return None;
        }
        let Stages { report, nodes, .. } = self.stages;
        let node = nodes[&at.node];
        let layers = at.layer.map_or_else(|| vec![LayerId(0), LayerId(1)], |layer| vec![layer]);
        let read = layers.iter().fold(0, |all, &layer| all | bits(&report.setting_inputs(node, layer)));
        let read = if compares_all(node) { u128::MAX } else { read };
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
        let mut found = Outputs::new();
        let previews = [before, now].map(Stages::new);
        let runs = previews.each_ref().map(Stages::runs);
        let reports = [before, now];
        let mut trace = |object, edited, layers| {
            let traces = [0, 1].map(|i| Trace::new(&previews[i], &runs[1 - i], object, edited));
            let mut behind = reports.map(|r| Behind::new(&r.run, join));
            let [old, new] = reports.map(|r| outputs(r, object));
            for (place, output) in new {
                let same = old.iter().filter_map(|&(other, old)| Some((place.compared(other)?, Some(old))));
                let mut same: Vec<_> = same.collect();
                if same.is_empty() {
                    same.push((place, None));
                }
                let count = if matches!(place, Place::Whole(..)) { 1 } else { layers };
                for (place, old) in same {
                    for id in (0..count).map(LayerId) {
                        let differs = old.is_none_or(|old| old.digest(before, id) != output.digest(now, id));
                        let ran = || output.address(now, id).is_some_and(|at| traces[1].is_new(at));
                        if differs || ran() {
                            let mut cause = traces[1].output(&mut behind[1], output, id);
                            // A stage that an edit turns off is only in the first preview.
                            if let Some(old) = old {
                                cause.join(&traces[0].output(&mut behind[0], old, id));
                            }
                            if cause == Cause::default() {
                                // The run is the same, and the layer is another one.
                                let own = now.plan.branches.iter().filter(|b| object.is_none_or(|id| b.id == id));
                                for b in own {
                                    let heights = Output::View(&b.layer_heights);
                                    cause.join(&traces[1].output(&mut behind[1], heights, id));
                                }
                            }
                            found.insert((place, id), cause);
                        }
                    }
                }
            }
        };
        let mut of_plate = 0;
        for branch in &now.plan.branches {
            let Some(old) = before.plan.branches.iter().find(|b| b.id == branch.id) else { continue };
            let edited = edits(&before.options(old), &now.options(branch));
            of_plate |= edited;
            trace(Some(branch.id), edited, layers_of(now, branch));
        }
        trace(None, of_plate, now.layers.len());
        Self { outputs: found }
    }

    /// The edited settings behind an output, and what else has changed.
    pub fn reason(&self, place: Place, id: LayerId) -> Option<String> {
        let Cause { edited, stage } = self.outputs.get(&(place, id))?;
        let numbers = OptionKey::ALL.into_iter().filter(|&key| edited & bit(key) != 0).map(setting_name);
        let switches = Switch::ALL.into_iter().filter(|&switch| edited & bit_of_switch(switch) != 0);
        let names: Vec<_> = numbers.chain(switches.map(|switch| switch.label().into())).collect();
        let settings = match names.len() {
            0 => None,
            1..=3 => Some(names.join(", ")),
            // Another profile can edit most of them.
            n => Some(format!("{} and {} more", names[..2].join(", "), n - 2)),
        };
        let all: Vec<_> = settings.into_iter().chain(stage.map(|(_, name)| name.to_owned())).collect();
        (!all.is_empty()).then(|| all.join(", "))
    }
}
