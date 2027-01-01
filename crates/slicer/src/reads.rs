//! Profile-independent provenance for graph inspection. Keep this metadata
//! beside port construction and outside computation keys. A stage may use
//! different parameters on the bed and at normal layer height.
use crate::procedures::{Binding, Variables};
use crate::{LayerId, Node, OptionKey, Plan, Report, Switch};
use pipeline::Port;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct SettingInputs {
    pub numeric: Vec<OptionKey>,
    pub switches: Vec<Switch>,
}

impl SettingInputs {
    fn new(numeric: Vec<OptionKey>) -> Self {
        Self { numeric, switches: Vec::new() }
    }
}

#[derive(Default)]
pub(crate) struct Reads {
    /// Of the first layer and the others.
    inputs: HashMap<u64, [SettingInputs; 2]>,
    /// The layers of the object, for stages whose first layer need not be on the bed.
    layers: HashMap<u64, Port<Range<usize>>>,
    /// The scripts of the printer, which read the settings that are behind their variables.
    scripts: HashMap<u64, (Port<Binding>, Arc<Variables>)>,
}
impl Reads {
    /// All that a stage reads at once. Later calls can only add to it.
    fn insert(&mut self, node: &Node, inputs: [SettingInputs; 2]) {
        let before = self.inputs.insert(node.id, inputs);
        debug_assert!(before.is_none(), "{} has its settings twice", node.name);
    }
    pub fn bind(&mut self, node: &Node, keys: impl Into<Vec<OptionKey>>) {
        let inputs = SettingInputs::new(keys.into());
        self.insert(node, [inputs.clone(), inputs]);
    }
    /// Counts the first layer of these stages among the given ones.
    pub fn within(&mut self, layers: &Port<Range<usize>>, nodes: &[Arc<Node>]) {
        self.layers.extend(nodes.iter().map(|node| (node.id, layers.clone())));
    }
    /// What else a stage reads, whether anything is bound to it already or not.
    pub fn also(&mut self, node: &Node, keys: &[OptionKey]) {
        for inputs in self.inputs.entry(node.id).or_default() {
            let new = keys.iter().filter(|key| !inputs.numeric.contains(key));
            let new: Vec<_> = new.copied().collect();
            inputs.numeric.extend(new);
        }
    }
    /// The settings without a number that a stage reads, after its numbers. Later calls add to it.
    pub fn switches(&mut self, node: &Node, switches: &[Switch]) {
        for inputs in self.inputs.entry(node.id).or_default() {
            let new = switches.iter().filter(|switch| !inputs.switches.contains(switch));
            let new: Vec<_> = new.copied().collect();
            inputs.switches.extend(new);
        }
    }
    pub fn first(&mut self, node: &Node, keys: impl Into<Vec<OptionKey>>) {
        self.inputs.entry(node.id).or_default()[0].numeric = keys.into();
    }
    /// The settings that the values of a script are made of. Its text tells which ones it needs.
    pub fn script(&mut self, node: &Node, binding: &Port<Binding>, variables: &Arc<Variables>) {
        self.scripts.insert(node.id, (binding.clone(), variables.clone()));
    }
    /// What decides on lines: these settings and the height of the layer.
    pub fn lines(&mut self, node: &Node, keys: impl Fn(bool) -> Vec<OptionKey>) {
        let inputs = [(true, OptionKey::FirstLayerHeight), (false, OptionKey::LayerHeight)];
        self.insert(
            node,
            inputs.map(|(first, height)| {
                let mut numeric = keys(first);
                numeric.push(height);
                SettingInputs::new(numeric)
            }),
        );
    }
}
impl Plan {
    /// Direct effective inputs. Upstream settings remain on their producers.
    pub fn setting_inputs(&self, node: &Node, layer: LayerId) -> SettingInputs {
        self.reads
            .inputs
            .get(&node.id)
            .map(|pair| pair[usize::from(layer.0 != 0)].clone())
            .unwrap_or_default()
    }
}
impl Report {
    /// As `Plan::setting_inputs()`, with the first layer that the object has in this run, and with
    /// what the scripts of the printer ask for.
    pub fn setting_inputs(&self, node: &Node, layer: LayerId) -> SettingInputs {
        let layers = self.plan.reads.layers.get(&node.id).and_then(|port| self.run.output(port));
        let start = layers.map_or(0, |layers| layers.start);
        let mut inputs = self.plan.setting_inputs(node, LayerId(layer.0.saturating_sub(start)));
        if let Some((binding, variables)) = self.plan.reads.scripts.get(&node.id)
            && let Some(binding) = self.run.output(binding)
        {
            inputs.numeric.extend(variables.settings(binding.requirements.iter().map(|r| &*r.name)));
        }
        inputs
    }
}
