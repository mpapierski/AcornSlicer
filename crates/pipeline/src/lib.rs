//! Typed, demand-driven computation. A port identifies a use in a plan, a key
//! identifies a calculation across plans, and an artifact identifies its value.
use rayon::prelude::*;
use std::any::{Any, TypeId};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod behind;
mod layers;
pub use behind::Behind;
pub use layers::{LayerId, LayerPort, LayerSchedule, LayerStack, Window, WindowSpec};

pub type Result<T> = std::result::Result<T, String>;
pub trait Data: Send + Sync + 'static {}
impl<T: Send + Sync + 'static> Data for T {}

/// Process-local. Rust Hash encodings are not a persistent file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    pub fn of(value: &impl Hash) -> Self {
        struct Digest(blake3::Hasher);
        impl Hasher for Digest {
            fn write(&mut self, bytes: &[u8]) {
                self.0.update(bytes);
            }
            fn finish(&self) -> u64 {
                u64::from_le_bytes(self.0.finalize().as_bytes()[..8].try_into().unwrap())
            }
        }
        let mut h = Digest(blake3::Hasher::new());
        value.hash(&mut h);
        Self(*h.0.finalize().as_bytes())
    }
    pub fn short(self) -> String {
        self.to_string()[..8].to_owned()
    }
}

/// All digits, to compare the results of two processes that run the same program.
impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&blake3::Hash::from_bytes(self.0).to_hex())
    }
}

/// A composite output can hold multiple artifacts. Hashing it (or projecting a
/// field) never walks the underlying arrays again.
pub struct Artifact<T> {
    value: Arc<T>,
    fingerprint: Fingerprint,
}
impl<T: Hash> Artifact<T> {
    pub fn new(value: T) -> Self {
        Self {
            fingerprint: Fingerprint::of(&value),
            value: Arc::new(value),
        }
    }
}
impl<T: Hash + Default> Default for Artifact<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}
impl<T> Artifact<T> {
    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }
}
impl<T> Clone for Artifact<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            fingerprint: self.fingerprint,
        }
    }
}
impl<T> Hash for Artifact<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The digest stands for the value.
        let Self { value: _, fingerprint } = self;
        fingerprint.hash(state);
    }
}
impl<T> Deref for Artifact<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

/// A stage is a deterministic function of its typed input and its own settings.
/// Hash every setting that affects the result. Increment VERSION when changing
/// the algorithm. UI labels and scheduling metadata are never cache keys.
pub trait Stage: Data + Hash {
    type Input: Data;
    type Output: Data + Hash;
    const NAME: &'static str;
    const VERSION: u32 = 1;
    fn settings(&self) -> String;
    /// Others wait for the result, so this must not wait for the Rayon pool: the thread could
    /// pick up work there that needs the same result. Parallel parts are stages of their own,
    /// for example of `map_items`.
    fn run(&self, input: &Self::Input) -> Result<Self::Output>;
    /// Approximate retained bytes, including nested heap allocations.
    fn bytes(output: &Self::Output) -> usize;
}

#[derive(Debug)]
pub struct Node {
    pub id: u64,
    pub name: &'static str,
    pub settings: String,
    pub inputs: Vec<Arc<Node>>,
    pub dependency: Dependency,
    /// Whether it computes something of its own. The others only select or join what stages
    /// gave, so that no run of theirs is recorded.
    pub is_stage: bool,
}

/// How an output addresses its immediate inputs. Only the logical graph
/// stores these edges. A layer request expands them on demand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dependency {
    Whole,
    Batch,
    /// Ordered occurrences in execution order, which can revisit a physical layer.
    Each,
    /// Ordered occurrences with a typed state passed between neighbours.
    Scan,
    /// The same from the last layer to the first.
    ScanDown,
    SameLayer,
    /// The first input at this layer and the second input as a whole.
    Shared,
    Window(WindowSpec),
    Schedule,
    At(LayerId),
    /// Half-open selection from a layer port.
    Range {
        start: usize,
        end: usize,
    },
    AllLayers,
}

impl Node {
    fn new(
        name: &'static str,
        settings: String,
        inputs: Vec<Arc<Node>>,
        dependency: Dependency,
    ) -> Arc<Self> {
        Arc::new(Self::numbered(name, settings, inputs, dependency, false))
    }

    fn of_stage<S: Stage>(stage: &S, input: &Arc<Node>, dependency: Dependency) -> Arc<Self> {
        Arc::new(Self::numbered(S::NAME, stage.settings(), vec![input.clone()], dependency, true))
    }

    fn numbered(
        name: &'static str,
        settings: String,
        inputs: Vec<Arc<Node>>,
        dependency: Dependency,
        is_stage: bool,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Self { id, name, settings, inputs, dependency, is_stage }
    }

    pub fn address(&self, layer: Option<LayerId>) -> Address {
        Address { node: self.id, layer }
    }

    /// The immediate inputs of one run, each with the layers that it reads, or None for all.
    /// No schedule has more layers than `count`.
    fn reads(
        &self,
        layer: Option<LayerId>,
        count: usize,
    ) -> impl Iterator<Item = (&Self, Option<Range<usize>>)> {
        let one = |id: LayerId| id.0..id.0 + 1;
        let layers = match (self.dependency, layer) {
            (Dependency::SameLayer | Dependency::Shared, _) => layer.map(one),
            (Dependency::At(id), _) => Some(one(id)),
            (Dependency::Scan, Some(id)) => Some(0..id.0 + 1),
            (Dependency::ScanDown, Some(id)) => Some(id.0..count),
            (Dependency::Window(spec), Some(id)) => Some(spec.inputs(id, count)),
            _ => None,
        };
        let shared = self.dependency == Dependency::Shared;
        let of = move |i| if shared && i > 0 { None } else { layers.clone() };
        self.inputs.iter().enumerate().map(move |(i, input)| (&**input, of(i)))
    }
}

/// A logical address is local to a plan. It never enters the content cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub node: u64,
    pub layer: Option<LayerId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageStats {
    pub logical: usize,
    pub unique_keys: usize,
    pub computed: usize,
    pub reused: usize,
    pub joined: usize,
}

impl StageStats {
    fn summarize(events: &HashMap<Address, Event>) -> HashMap<u64, Self> {
        let mut stats = HashMap::<u64, Self>::new();
        let mut keys = HashSet::new();
        for (addr, event) in events {
            let item = stats.entry(addr.node).or_default();
            item.logical += 1;
            item.unique_keys += usize::from(keys.insert((addr.node, event.key)));
            match event.action {
                Action::Computed => item.computed += 1,
                Action::Reused => item.reused += 1,
                Action::Joined => item.joined += 1,
            }
        }
        stats
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Computed,
    Joined,
    Reused,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub node: Arc<Node>,
    /// Settings, implementation identity, version and input content together.
    pub key: Fingerprint,
    pub input: Fingerprint,
    pub output: Fingerprint,
    pub action: Action,
    pub elapsed: Duration,
}

type Erased = Arc<dyn Any + Send + Sync>;
type Key = (TypeId, Fingerprint);
type Slot = Arc<OnceLock<Result<Erased>>>;
struct Entry {
    slot: Slot,
    used: u64,
    bytes: usize,
}
#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    // Only finished entries are eligible for eviction. A full table scan per
    // evicted layer would make memory pressure quadratic.
    lru: BTreeMap<u64, Key>,
    clock: u64,
    bytes: usize,
}
impl Cache {
    fn slot(&mut self, key: Key) -> Slot {
        self.clock += 1;
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            slot: Slot::default(),
            used: 0,
            bytes: 0,
        });
        if entry.bytes > 0 {
            self.lru.remove(&entry.used);
            self.lru.insert(self.clock, key);
        }
        entry.used = self.clock;
        entry.slot.clone()
    }
    fn finish(&mut self, key: Key, bytes: Option<usize>, budget: usize) {
        // Do not flush useful entries to make room for a value that cannot fit.
        let Some(size) = bytes.map(|n| n.max(256)).filter(|&n| n <= budget) else {
            self.entries.remove(&key);
            return;
        };
        let Some(entry) = self.entries.get_mut(&key) else {
            return;
        };
        entry.bytes = size;
        self.bytes += entry.bytes;
        self.lru.insert(entry.used, key);
        while self.bytes > budget {
            let (_, oldest) = self.lru.pop_first().expect("nonempty weighted cache");
            self.bytes -= self.entries.remove(&oldest).unwrap().bytes;
        }
    }
}

/// Shared across snapshots. Call evaluate on a worker; independent branches
/// share the Rayon pool, including across simultaneous requests.
#[derive(Clone)]
pub struct Engine {
    cache: Arc<Mutex<Cache>>,
    budget: usize,
}
impl Engine {
    pub fn new(cache_bytes: usize) -> Self {
        Self {
            cache: Arc::default(),
            budget: cache_bytes,
        }
    }
    /// How many bytes the results in the cache have, as `Stage::bytes()` counts them.
    pub fn cached_bytes(&self) -> usize {
        self.cache.lock().unwrap().bytes
    }
    pub fn evaluate<T: Data>(&self, port: &Port<T>, superseded: &AtomicBool) -> Result<Evaluation<T>> {
        let run = Run {
            engine: self,
            superseded,
            events: Mutex::default(),
            outputs: Mutex::default(),
            layers: Mutex::default(),
        };
        let value = port.get(&run)?;
        let events = run.events.into_inner().unwrap();
        Ok(Evaluation {
            value,
            stats: StageStats::summarize(&events),
            events,
            layers: run.layers.into_inner().unwrap(),
            outputs: run.outputs.into_inner().unwrap(),
            visited: OnceLock::new(),
        })
    }
}
thread_local! {
    /// Whether this thread reads a layer that others wait for.
    static AWAITED: Cell<bool> = const { Cell::new(false) };
}

/// Read a layer for its slot, which makes others wait.
fn awaited<T>(read: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            AWAITED.set(self.0);
        }
    }
    let _restore = Restore(AWAITED.replace(true));
    read()
}

/// Independent reads in parallel, with the results in order. A thread that waits for the pool
/// works on what else there is, which could be waiting for a layer that this thread has yet to
/// finish. So a thread that others wait for does all of them itself.
///
/// Of several errors it is the one with the lowest index, whichever comes first. Rayon could give
/// any of them. All reads before the lowest that fails take place, since only those above an error
/// are left out.
fn parallel<T: Send>(
    indices: Range<usize>,
    read: impl Fn(usize) -> Result<T> + Send + Sync,
) -> Result<Vec<T>> {
    if AWAITED.get() {
        return indices.map(read).collect();
    }
    let failed = AtomicUsize::new(usize::MAX);
    let read = |i| {
        let needed = i < failed.load(Ordering::Relaxed);
        needed.then(|| read(i).inspect_err(|_| _ = failed.fetch_min(i, Ordering::Relaxed)))
    };
    let results: Vec<_> = indices.into_par_iter().map(read).collect();
    results.into_iter().flatten().collect()
}

struct Run<'a> {
    engine: &'a Engine,
    superseded: &'a AtomicBool,
    events: Mutex<HashMap<Address, Event>>,
    layers: Mutex<HashMap<Address, Slot>>,
    outputs: Mutex<HashMap<u64, Erased>>,
}

impl Run<'_> {
    // Resolve dependencies before acquiring a slot. Identical keys join a
    // computation even when the requests have different logical addresses.
    fn compute<S: Stage>(
        &self,
        node: &Arc<Node>,
        layer: Option<LayerId>,
        stage: &S,
        value: &Artifact<S::Input>,
    ) -> Result<Artifact<S::Output>> {
        let address = node.address(layer);
        if self.superseded.load(Ordering::Relaxed) {
            return Err("Request superseded".into());
        }
        let key = Fingerprint::of(&(std::any::type_name::<S>(), S::VERSION, stage, value));
        let id = (TypeId::of::<S>(), key);
        let slot = self.engine.cache.lock().unwrap().slot(id);
        let mut action = if slot.get().is_some() {
            Action::Reused
        } else {
            Action::Joined
        };
        let start = Instant::now();
        let result = slot.get_or_init(|| {
            action = Action::Computed;
            stage.run(value).map(|v| Arc::new(Artifact::new(v)) as Erased)
        });
        let output = result
            .as_ref()
            .map(|v| v.downcast_ref::<Artifact<S::Output>>().unwrap());
        if action == Action::Computed {
            let bytes = output.as_ref().ok().map(|o| S::bytes(o));
            self.engine
                .cache
                .lock()
                .unwrap()
                .finish(id, bytes, self.engine.budget);
        }
        let output = output.map_err(Clone::clone)?;
        let event = Event {
            node: node.clone(),
            key,
            input: value.fingerprint(),
            output: output.fingerprint(),
            action,
            elapsed: start.elapsed(),
        };
        // Multiple concurrent consumers can request one logical port.
        // A late reader must not hide that the stage ran in this evaluation.
        let mut events = self.events.lock().unwrap();
        let replace = events.get(&address).is_none_or(|old| match old.action {
            Action::Computed => false,
            Action::Joined => action == Action::Computed,
            Action::Reused => true,
        });
        if replace {
            events.insert(address, event);
        }
        Ok(output.clone())
    }
}

pub struct Evaluation<T> {
    pub value: Artifact<T>,
    pub events: HashMap<Address, Event>,
    stats: HashMap<u64, StageStats>,
    layers: HashMap<Address, Slot>,
    outputs: HashMap<u64, Erased>,
    visited: OnceLock<Visited>,
}

/// The layers of each node that were read or ran, and how many layers there are at most.
struct Visited {
    layers: HashMap<u64, Vec<LayerId>>,
    count: usize,
}

/// A layer of a node, or all of it.
type Place<'a> = (&'a Node, Option<LayerId>);

/// What stands behind a read.
enum Origin<'a> {
    Run(Address),
    /// The node has no run for all layers, only for each of these.
    Layers(&'a [LayerId]),
    /// A projection.
    Inputs,
    /// Nobody asked for it. An object can have fewer layers than another.
    Nothing,
}

impl<T> Evaluation<T> {
    pub fn stage_stats(&self) -> impl Iterator<Item = &StageStats> {
        self.stats.values()
    }
    pub fn stats(&self, node: &Node) -> StageStats {
        self.stats.get(&node.id).copied().unwrap_or_default()
    }

    pub fn event(&self, node: &Node, layer: Option<LayerId>) -> Option<&Event> {
        self.events.get(&node.address(layer))
    }

    fn visited(&self) -> &Visited {
        self.visited.get_or_init(|| {
            let mut layers: HashMap<u64, Vec<LayerId>> = HashMap::new();
            let ran = self.events.keys().filter(|run| !self.layers.contains_key(run));
            let read = self.layers.keys().chain(ran);
            for (node, layer) in read.filter_map(|run| Some((run.node, run.layer?))) {
                layers.entry(node).or_default().push(layer);
            }
            let count = layers.values().flatten().map(|layer| layer.0 + 1).max().unwrap_or(0);
            Visited { layers, count }
        })
    }

    fn origin(&self, node: &Node, layer: Option<LayerId>) -> Origin<'_> {
        let (address, whole) = (node.address(layer), node.address(None));
        if self.events.contains_key(&address) {
            Origin::Run(address)
        } else if self.layers.contains_key(&address) {
            Origin::Inputs
        } else if self.events.contains_key(&whole) {
            Origin::Run(whole)
        } else if let (None, Some(layers)) = (layer, self.visited().layers.get(&node.id)) {
            Origin::Layers(layers)
        } else if self.outputs.contains_key(&node.id) {
            Origin::Inputs
        } else {
            Origin::Nothing
        }
    }

    /// The runs of stages whose outputs a run of this node reads. Projections have no runs of
    /// their own, so those behind them count. What reads the heights of layers counts as
    /// reading the layers. `Behind` goes the same ways, but only once for many runs.
    pub fn sources(&self, node: &Node, layer: Option<LayerId>) -> Vec<Address> {
        fn open<'a>(node: &'a Node, layer: Option<LayerId>, count: usize, all: &mut Vec<Place<'a>>) {
            for (input, layers) in node.reads(layer, count) {
                match layers {
                    Some(layers) => all.extend(layers.map(|i| (input, Some(LayerId(i))))),
                    None => all.push((input, None)),
                }
            }
        }
        let count = self.visited().count;
        let (mut out, mut seen, mut places) = (Vec::new(), HashSet::new(), Vec::new());
        open(node, layer, count, &mut places);
        while let Some((node, layer)) = places.pop() {
            let place = node.address(layer);
            if !seen.insert(place) {
                continue;
            }
            match self.origin(node, layer) {
                Origin::Run(run) if run == place || seen.insert(run) => out.push(run),
                Origin::Layers(layers) => places.extend(layers.iter().map(|&id| (node, Some(id)))),
                Origin::Inputs => open(node, layer, count, &mut places),
                Origin::Run(_) | Origin::Nothing => {}
            }
        }
        out
    }

    pub fn layer_output<U: Data>(&self, port: &LayerPort<U>, id: LayerId) -> Option<&Artifact<U>> {
        let slot = self.layers.get(&port.node.address(Some(id)))?;
        slot.get()?.as_ref().ok()?.downcast_ref()
    }

    /// Read an intermediate artifact without submitting a second evaluation.
    pub fn output<U: Data>(&self, port: &Port<U>) -> Option<&Artifact<U>> {
        self.outputs.get(&port.node.id)?.downcast_ref()
    }
}

type Eval<T> = dyn Fn(&Run, &Arc<Node>) -> Result<Artifact<T>> + Send + Sync;
pub struct Port<T> {
    pub node: Arc<Node>,
    eval: Arc<Eval<T>>,
}
impl<T: Data> Port<T> {
    fn new(
        name: &'static str,
        settings: String,
        inputs: Vec<Arc<Node>>,
        eval: impl Fn(&Run, &Arc<Node>) -> Result<Artifact<T>> + Send + Sync + 'static,
    ) -> Self {
        Self::with_dependency(name, settings, inputs, Dependency::Whole, eval)
    }
    fn with_dependency(
        name: &'static str,
        settings: String,
        inputs: Vec<Arc<Node>>,
        dependency: Dependency,
        eval: impl Fn(&Run, &Arc<Node>) -> Result<Artifact<T>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            node: Node::new(name, settings, inputs, dependency),
            eval: Arc::new(eval),
        }
    }
    fn of_stage<S: Stage>(
        stage: S,
        input: &Arc<Node>,
        dependency: Dependency,
        eval: impl Fn(&Run, &Arc<Node>, &S) -> Result<Artifact<T>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            node: Node::of_stage(&stage, input, dependency),
            eval: Arc::new(move |run, node| eval(run, node, &stage)),
        }
    }
    fn get(&self, run: &Run) -> Result<Artifact<T>> {
        if run.superseded.load(Ordering::Relaxed) {
            return Err("Request superseded".into());
        }
        if let Some(value) = run.outputs.lock().unwrap().get(&self.node.id) {
            return Ok(value.downcast_ref::<Artifact<T>>().unwrap().clone());
        }
        let output = (self.eval)(run, &self.node)?;
        run.outputs
            .lock()
            .unwrap()
            .insert(self.node.id, Arc::new(output.clone()));
        Ok(output)
    }
    pub fn source(label: &'static str, value: Artifact<T>) -> Self {
        Self::new(label, String::new(), vec![], move |_, _| Ok(value.clone()))
    }
    pub fn then<S: Stage<Input = T>>(&self, stage: S) -> Port<S::Output> {
        let input = self.clone();
        Port::of_stage(stage, &self.node, Dependency::Whole, move |run, node, stage| {
            let value = input.get(run)?;
            run.compute(node, None, stage, &value)
        })
    }
    /// Select a small content-addressed input before the next stage's cache
    /// lookup. Like select, this adapter runs without its own cache entry.
    pub fn derive<U: Data + Hash>(
        &self,
        label: &'static str,
        select: impl Fn(&T) -> U + Send + Sync + 'static,
    ) -> Port<U> {
        let input = self.clone();
        Port::new(label, String::new(), vec![self.node.clone()], move |r, _| {
            Ok(Artifact::new(select(&*input.get(r)?)))
        })
    }
    pub fn select<U: Data>(&self, label: &'static str, field: fn(&T) -> &Artifact<U>) -> Port<U> {
        let input = self.clone();
        Port::new(label, String::new(), vec![self.node.clone()], move |run, _| {
            Ok(field(&*input.get(run)?).clone())
        })
    }
    pub fn zip<U: Data>(&self, other: &Port<U>) -> Port<(Artifact<T>, Artifact<U>)> {
        let (a, b) = (self.clone(), other.clone());
        Port::new(
            "Pair",
            String::new(),
            vec![a.node.clone(), b.node.clone()],
            move |r, _| Ok(Artifact::new((a.get(r)?, b.get(r)?))),
        )
    }
    pub fn gather(ports: Vec<Self>) -> Port<Vec<Artifact<T>>> {
        Port::new(
            "Gather",
            String::new(),
            ports.iter().map(|p| p.node.clone()).collect(),
            move |run, _| {
                parallel(0..ports.len(), |i| ports[i].get(run)).map(Artifact::new)
            },
        )
    }
}
impl<T: Data> Port<Vec<Artifact<T>>> {
    /// Cache each step by content and incoming state. A suffix can rejoin
    /// the cache as soon as the state converges, even at a new ordinal.
    pub fn scan_items<C: Data + Hash + Clone, S: Stage<Input = (Artifact<T>, Artifact<C>)>>(
        &self,
        initial: C,
        stage: S,
        next: fn(&S::Output) -> C,
    ) -> Port<Vec<Artifact<S::Output>>> {
        let input = self.clone();
        Port::of_stage(stage, &self.node, Dependency::Scan, move |run, node, stage| {
            let items = input.get(run)?;
            let mut state = Artifact::new(initial.clone());
            let mut outputs = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let pair = Artifact::new((item.clone(), state));
                let result = run.compute(node, Some(LayerId(i)), stage, &pair)?;
                state = Artifact::new(next(&result));
                outputs.push(result);
            }
            Ok(Artifact::new(outputs))
        })
    }

    /// One independent address per item. The event index is the ordinal in
    /// this batch, while only the item's content contributes to the cache key.
    pub fn map_items<S: Stage<Input = T>>(&self, stage: S) -> Port<Vec<Artifact<S::Output>>> {
        let input = self.clone();
        Port::of_stage(stage, &self.node, Dependency::Each, move |run, node, stage| {
            let items = input.get(run)?;
            let compute = |i| run.compute(node, Some(LayerId(i)), stage, &items[i]);
            parallel(0..items.len(), compute).map(Artifact::new)
        })
    }
}

impl<T> Clone for Port<T> {
    fn clone(&self) -> Self {
        Self {
            node: self.node.clone(),
            eval: self.eval.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    #[derive(Hash)]
    struct Add(u32);
    impl Stage for Add {
        type Input = u32;
        type Output = u32;
        const NAME: &'static str = "Add";
        fn settings(&self) -> String {
            self.0.to_string()
        }
        fn run(&self, n: &u32) -> Result<u32> {
            Ok(n + self.0)
        }
        fn bytes(_: &u32) -> usize {
            size_of::<u32>()
        }
    }

    #[test]
    fn least_recently_used_versions_are_evicted() {
        let engine = Engine::new(512);
        let source = Port::source("Source", Artifact::new(3));
        let action = |n| {
            let port = source.then(Add(n));
            let out = engine.evaluate(&port, &AtomicBool::new(false)).unwrap();
            assert_eq!(*out.value, 3 + n);
            out.events[&port.node.address(None)].action
        };
        assert_eq!(action(1), Action::Computed);
        assert_eq!(action(2), Action::Computed);
        assert_eq!(action(1), Action::Reused);
        assert_eq!(action(3), Action::Computed);
        assert_eq!(action(1), Action::Reused);
        assert_eq!(action(2), Action::Computed);
    }

    // The test gates the first execution. Synchronization does not affect the value.
    struct Gated(Arc<Barrier>, Arc<AtomicBool>);
    impl Hash for Gated {
        fn hash<H: Hasher>(&self, _: &mut H) {}
    }
    impl Stage for Gated {
        type Input = u32;
        type Output = u32;
        const NAME: &'static str = "Gated";
        fn settings(&self) -> String {
            String::new()
        }
        fn run(&self, n: &u32) -> Result<u32> {
            if self.1.swap(true, Ordering::SeqCst) {
                return Err("duplicate execution".into());
            }
            self.0.wait();
            self.0.wait();
            Ok(*n)
        }
        fn bytes(_: &u32) -> usize {
            size_of::<u32>()
        }
    }

    #[test]
    fn superseding_a_request_preserves_its_in_flight_work() {
        let engine = Engine::new(1024);
        let gate = Arc::new(Barrier::new(2));
        let shared = Port::source("Source", Artifact::new(7)).then(Gated(gate.clone(), Arc::default()));
        let stale = shared.then(Add(1));
        let fresh = shared.then(Add(2));
        let superseded = AtomicBool::new(false);
        thread::scope(|scope| {
            let old = scope.spawn(|| engine.evaluate(&stale, &superseded));
            gate.wait();
            superseded.store(true, Ordering::Relaxed);
            let current = scope.spawn(|| engine.evaluate(&fresh, &AtomicBool::new(false)));
            // Wait until the second request has acquired the same cache entry.
            let start = Instant::now();
            while engine.cache.lock().unwrap().clock < 2 && start.elapsed() < Duration::from_secs(5) {
                thread::yield_now();
            }
            gate.wait();
            assert_eq!(old.join().unwrap().err().as_deref(), Some("Request superseded"));
            let out = current.join().unwrap().unwrap();
            assert_eq!(*out.value, 9);
            assert_ne!(out.events[&shared.node.address(None)].action, Action::Computed);
            // The abandoned branch never reached its second stage.
            let retry = engine.evaluate(&stale, &AtomicBool::new(false)).unwrap();
            assert_eq!(retry.events[&stale.node.address(None)].action, Action::Computed);
            assert_eq!(retry.events[&shared.node.address(None)].action, Action::Reused);
        });
    }

    #[test]
    fn failure_can_be_retried() {
        #[derive(Hash)]
        struct Fallible;
        impl Stage for Fallible {
            type Input = u32;
            type Output = u32;
            const NAME: &'static str = "Fallible";
            fn settings(&self) -> String {
                String::new()
            }
            fn run(&self, n: &u32) -> Result<u32> {
                static FAILED: AtomicBool = AtomicBool::new(false);
                if FAILED.swap(true, Ordering::SeqCst) {
                    Ok(*n)
                } else {
                    Err("failed".into())
                }
            }
            fn bytes(_: &u32) -> usize {
                size_of::<u32>()
            }
        }
        let engine = Engine::new(1024);
        let port = Port::source("Source", Artifact::new(3)).then(Fallible);
        let flag = AtomicBool::new(false);
        assert!(engine.evaluate(&port, &flag).is_err());
        assert_eq!(*engine.evaluate(&port, &flag).unwrap().value, 3);
    }
}
