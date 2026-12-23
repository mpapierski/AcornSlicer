//! What the runs behind others tell, without going through all of them for each.
use super::{Address, Evaluation, LayerId, Node, Origin};
use std::collections::HashMap;
use std::ops::Range;

/// Asks the `Evaluation::sources` of runs and joins their answers. Each run is asked once.
///
/// What reads the heights of layers counts as reading all of them, a step of a scan reads the
/// layers up to its own, and a window can be as wide as the schedule. So the lists of sources of
/// all runs together are quadratic in the number of layers. This keeps the answers of whole
/// ports and of blocks of layers, and a run joins only a few of them.
pub struct Behind<'a, T, V> {
    evaluation: &'a Evaluation<T>,
    join: fn(&mut V, &V),
    reads: HashMap<Address, V>,
    /// By the input, the first layer and how many there are, which is a power of two.
    blocks: HashMap<(u64, usize, usize), V>,
}

/// The answer of one run.
type Ask<'q, 'a, T, V> = dyn Fn(&mut Behind<'a, T, V>, Address) -> V + 'q;

impl<'a, T, V: Clone + Default> Behind<'a, T, V> {
    /// `join` must not depend on the order of the answers, nor on getting one of them twice. The
    /// default is the answer of no runs.
    pub fn new(evaluation: &'a Evaluation<T>, join: fn(&mut V, &V)) -> Self {
        Self { evaluation, join, reads: HashMap::new(), blocks: HashMap::new() }
    }

    /// The joined answers of `Evaluation::sources`. `ask` has to give the same answer for a run
    /// every time. It can go on to the sources of the run.
    pub fn sources(&mut self, node: &Node, layer: Option<LayerId>, ask: &Ask<'_, 'a, T, V>) -> V {
        let mut all = V::default();
        for (input, layers) in node.reads(layer, self.evaluation.visited().count) {
            let answer = match layers {
                Some(layers) => self.layers(input, layers, ask),
                None => self.read(input, None, ask),
            };
            (self.join)(&mut all, &answer);
        }
        all
    }

    /// The answer of one run.
    pub fn run(&mut self, at: Address, ask: &Ask<'_, 'a, T, V>) -> V {
        if let Some(known) = self.reads.get(&at) {
            return known.clone();
        }
        let answer = ask(self, at);
        self.reads.insert(at, answer.clone());
        answer
    }

    fn read(&mut self, node: &Node, layer: Option<LayerId>, ask: &Ask<'_, 'a, T, V>) -> V {
        let place = node.address(layer);
        if let Some(known) = self.reads.get(&place) {
            return known.clone();
        }
        let answer = match self.evaluation.origin(node, layer) {
            Origin::Run(run) => return self.run(run, ask),
            Origin::Layers(layers) => {
                let mut all = V::default();
                for &layer in layers {
                    (self.join)(&mut all, &self.read(node, Some(layer), ask));
                }
                all
            }
            Origin::Inputs => self.sources(node, layer, ask),
            Origin::Nothing => V::default(),
        };
        self.reads.insert(place, answer.clone());
        answer
    }

    /// Layers of one input, in as few blocks as there can be.
    fn layers(&mut self, node: &Node, mut layers: Range<usize>, ask: &Ask<'_, 'a, T, V>) -> V {
        let mut all = V::default();
        while !layers.is_empty() {
            let size = 1 << layers.start.trailing_zeros().min(layers.len().ilog2());
            (self.join)(&mut all, &self.block(node, layers.start, size, ask));
            layers.start += size;
        }
        all
    }

    fn block(&mut self, node: &Node, first: usize, size: usize, ask: &Ask<'_, 'a, T, V>) -> V {
        if size == 1 {
            return self.read(node, Some(LayerId(first)), ask);
        }
        let place = (node.id, first, size);
        if let Some(known) = self.blocks.get(&place) {
            return known.clone();
        }
        let mut both = self.block(node, first, size / 2, ask);
        (self.join)(&mut both, &self.block(node, first + size / 2, size / 2, ask));
        self.blocks.insert(place, both.clone());
        both
    }
}
