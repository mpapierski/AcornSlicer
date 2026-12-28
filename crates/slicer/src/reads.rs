//! Profile-independent provenance for graph inspection. Keep this metadata
//! beside port construction and outside computation keys. A stage may use
//! different parameters on the bed and at normal layer height.
use crate::{BeadShape, LayerId, Node, OptionKey, Plan, Report, Switch};
use pipeline::Port;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct SettingInputs {
    pub numeric: Vec<OptionKey>,
    /// Not all stages of the older algorithms name theirs.
    pub switches: Vec<Switch>,
    pub bead: bool,
}

impl SettingInputs {
    fn new(numeric: Vec<OptionKey>, bead: bool) -> Self {
        Self { numeric, switches: Vec::new(), bead }
    }
}

#[derive(Default)]
pub(crate) struct Reads {
    /// Of the first layer and the others.
    inputs: HashMap<u64, [SettingInputs; 2]>,
    /// The layers of the object, for stages whose first layer need not be on the bed.
    layers: HashMap<u64, Port<Range<usize>>>,
}
impl Reads {
    /// All that a stage reads at once. Later calls can only add to it.
    fn insert(&mut self, node: &Node, inputs: [SettingInputs; 2]) {
        let before = self.inputs.insert(node.id, inputs);
        debug_assert!(before.is_none(), "{} has its settings twice", node.name);
    }
    pub fn bind(&mut self, node: &Node, keys: impl Into<Vec<OptionKey>>) {
        let inputs = SettingInputs::new(keys.into(), false);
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
    pub fn deposition(
        &mut self,
        node: &Node,
        bridges: crate::BridgeSettings,
        keys: impl Into<Vec<OptionKey>>,
    ) {
        let mut numeric = keys.into();
        if bridges.enabled && !bridges.thick_external {
            numeric.push(OptionKey::BridgeFlow);
        }
        let inputs = SettingInputs::new(numeric, true);
        self.insert(node, [inputs.clone(), inputs]);
    }
    pub fn first(&mut self, node: &Node, keys: impl Into<Vec<OptionKey>>) {
        self.inputs.entry(node.id).or_default()[0].numeric = keys.into();
    }
    pub fn first_line(&mut self, node: &Node, shape: BeadShape, keys: impl Into<Vec<OptionKey>>) {
        let mut numeric = keys.into();
        if shape == BeadShape::Rounded {
            numeric.push(OptionKey::FirstLayerHeight);
        }
        self.inputs.entry(node.id).or_default()[0] = SettingInputs::new(numeric, true);
    }
    pub fn lines(&mut self, node: &Node, shape: BeadShape, keys: impl Fn(bool) -> Vec<OptionKey>) {
        self.insert(
            node,
            [true, false].map(|first| {
                let mut numeric = keys(first);
                if shape == BeadShape::Rounded {
                    numeric.push(if first {
                        OptionKey::FirstLayerHeight
                    } else {
                        OptionKey::LayerHeight
                    });
                }
                SettingInputs::new(numeric, true)
            }),
        );
    }
    pub fn pitch(&mut self, node: &Node, shape: BeadShape, mut numeric: Vec<OptionKey>) {
        if shape == BeadShape::Rounded {
            numeric.push(OptionKey::LayerHeight);
        }
        let inputs = SettingInputs::new(numeric, true);
        self.insert(node, [inputs.clone(), inputs]);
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
    /// As `Plan::setting_inputs()`, with the first layer that the object has in this run.
    pub fn setting_inputs(&self, node: &Node, layer: LayerId) -> SettingInputs {
        let layers = self.plan.reads.layers.get(&node.id).and_then(|port| self.run.output(port));
        let start = layers.map_or(0, |layers| layers.start);
        self.plan.setting_inputs(node, LayerId(layer.0.saturating_sub(start)))
    }
}
