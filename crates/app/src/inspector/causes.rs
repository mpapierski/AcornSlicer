//! Which edited settings are behind the outputs of a preview that differ from those of the one
//! before it.
use super::{digest, node, setting_name};
use profiles::OptionKey;
use slicer::{Address, Branch, Fingerprint, LayerId, Node, Report};
use std::collections::{BTreeMap, HashMap, HashSet};
use viewport::Feature;

/// Edited settings that runs behind an output read, and the first stage that ran on something
/// new without one of them. Others are the mesh, for example, and switches.
#[derive(Clone, Default)]
struct Cause {
    /// One bit for each of `OptionKey::ALL`.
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

type Outputs = HashMap<(mesh::ObjectId, usize, LayerId), Cause>;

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
type Run = (Vec<mesh::ObjectId>, Option<LayerId>, Fingerprint);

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

    fn run(&self, at: Address, key: Fingerprint) -> Run {
        (self.objects[&at.node].clone(), at.layer, key)
    }

    fn runs(&self) -> HashSet<Run> {
        self.report.run.events.iter().map(|(&at, event)| self.run(at, event.key)).collect()
    }
}

/// Goes back from an output of one object through the runs that the other preview does not have.
struct Trace<'a> {
    stages: &'a Stages<'a>,
    others: &'a HashSet<Run>,
    object: mesh::ObjectId,
    edited: u128,
    /// None for runs that are the same in both.
    found: HashMap<Address, Option<Cause>>,
}

impl Trace<'_> {
    fn output(&mut self, node: &Node, layer: LayerId) -> Cause {
        let run = &self.stages.report.run;
        let own = [Some(layer), None].map(|layer| node.address(layer));
        // Projections have no runs.
        let made = own.into_iter().find(|at| run.events.contains_key(at));
        let runs = made.map_or_else(|| run.sources(node, Some(layer)), |at| vec![at]);
        let mut cause = Cause::default();
        for at in runs {
            cause.join(&self.run(at).unwrap_or_default());
        }
        cause
    }

    fn run(&mut self, at: Address) -> Option<Cause> {
        if let Some(found) = self.found.get(&at) {
            return found.clone();
        }
        let Stages { report, nodes, objects } = self.stages;
        let (node, event) = (nodes[&at.node], &report.run.events[&at]);
        let owners = &objects[&at.node];
        let foreign = !owners.is_empty() && !owners.contains(&self.object);
        let new = !foreign && !self.others.contains(&self.stages.run(at, event.key));
        let cause = new.then(|| {
            let mut cause = Cause::default();
            let layers = at.layer.map_or_else(|| vec![LayerId(0), LayerId(1)], |layer| vec![layer]);
            for key in layers.iter().flat_map(|&layer| report.plan.setting_inputs(node, layer).numeric) {
                cause.edited |= self.edited & bit(key);
            }
            let mut known = cause.edited != 0;
            for source in report.run.sources(node, at.layer) {
                if let Some(of_source) = self.run(source) {
                    cause.join(&of_source);
                    known = true;
                }
            }
            if !known {
                cause.stage = Some((node.id, node.name));
            }
            cause
        });
        self.found.insert(at, cause.clone());
        cause
    }
}

fn bit(key: OptionKey) -> u128 {
    const { assert!(OptionKey::ALL.len() <= 128) };
    let place = OptionKey::ALL.iter().position(|&other| other == key);
    1 << place.expect("a setting that is not in the list")
}

impl Causes {
    pub fn new(before: &Report, now: &Report) -> Self {
        let mut outputs = Outputs::new();
        let previews = [before, now].map(Stages::new);
        let runs = previews.each_ref().map(Stages::runs);
        for branch in &now.plan.branches {
            let Some(old) = before.plan.branches.iter().find(|b| b.id == branch.id) else { continue };
            let options = [before.options(old), now.options(branch)];
            let differs = |key: &OptionKey| key.get(&options[0]) != key.get(&options[1]);
            let edited = OptionKey::ALL.into_iter().filter(differs).fold(0, |all, key| all | bit(key));
            let trace = |i: usize| Trace {
                stages: &previews[i],
                others: &runs[1 - i],
                object: branch.id,
                edited,
                found: HashMap::new(),
            };
            let mut traces = [trace(0), trace(1)];
            let layers = [(before, old), (now, branch)].map(|(r, b)| r.run.output(&b.cut).unwrap().layers.len());
            for f in Feature::ALL {
                for id in (0..layers[0].min(layers[1])).map(LayerId) {
                    if digest(before, old, f, id) != digest(now, branch, f, id) {
                        // A stage that an edit turns off is only in the first preview.
                        let mut cause = traces[0].output(maker(old, f), id);
                        cause.join(&traces[1].output(maker(branch, f), id));
                        outputs.insert((branch.id, f as usize, id), cause);
                    }
                }
            }
        }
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

    pub fn names(&self, object: mesh::ObjectId, f: Feature, id: LayerId) -> Names {
        let Cause { edited, stage } = self.outputs.get(&(object, f as usize, id)).cloned().unwrap_or_default();
        let names = OptionKey::ALL.into_iter().filter(|&key| edited & bit(key) != 0).map(setting_name);
        let names: Vec<_> = names.collect();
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
