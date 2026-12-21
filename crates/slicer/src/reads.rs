//! Profile-independent provenance for graph inspection. Keep this metadata
//! beside port construction and outside computation keys. A stage may use
//! different parameters on the bed and at normal layer height.
use crate::{BeadShape, LayerId, Node, OptionKey, Plan};
use std::collections::HashMap;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct SettingInputs {
    pub numeric: Vec<OptionKey>,
    pub bead: bool,
}

#[derive(Default)]
pub(crate) struct Reads(HashMap<u64, [SettingInputs; 2]>);
impl Reads {
    pub fn bind(&mut self, node: &Node, keys: impl Into<Vec<OptionKey>>) {
        let inputs = SettingInputs {
            numeric: keys.into(),
            bead: false,
        };
        self.0.insert(node.id, [inputs.clone(), inputs]);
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
        let inputs = SettingInputs { numeric, bead: true };
        self.0.insert(node.id, [inputs.clone(), inputs]);
    }
    pub fn first(&mut self, node: &Node, keys: impl Into<Vec<OptionKey>>) {
        self.0.entry(node.id).or_default()[0].numeric = keys.into();
    }
    pub fn first_line(&mut self, node: &Node, shape: BeadShape, keys: impl Into<Vec<OptionKey>>) {
        let mut numeric = keys.into();
        if shape == BeadShape::Rounded {
            numeric.push(OptionKey::FirstLayerHeight);
        }
        self.0.entry(node.id).or_default()[0] = SettingInputs {
            numeric,
            bead: true,
        };
    }
    pub fn lines(&mut self, node: &Node, shape: BeadShape, keys: impl Fn(bool) -> Vec<OptionKey>) {
        self.0.insert(
            node.id,
            [true, false].map(|first| {
                let mut numeric = keys(first);
                if shape == BeadShape::Rounded {
                    numeric.push(if first {
                        OptionKey::FirstLayerHeight
                    } else {
                        OptionKey::LayerHeight
                    });
                }
                SettingInputs { numeric, bead: true }
            }),
        );
    }
    pub fn pitch(&mut self, node: &Node, shape: BeadShape, mut numeric: Vec<OptionKey>) {
        if shape == BeadShape::Rounded {
            numeric.push(OptionKey::LayerHeight);
        }
        let inputs = SettingInputs { numeric, bead: true };
        self.0.insert(node.id, [inputs.clone(), inputs]);
    }
}
impl Plan {
    /// Direct effective inputs. Upstream settings remain on their producers.
    pub fn setting_inputs(&self, node: &Node, layer: LayerId) -> SettingInputs {
        self.reads
            .0
            .get(&node.id)
            .map(|pair| pair[usize::from(layer.0 != 0)].clone())
            .unwrap_or_default()
    }
}
