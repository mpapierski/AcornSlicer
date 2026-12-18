//! Typed, demand-driven computation. A port identifies a use in a plan, a key
//! identifies a calculation across plans, and an artifact identifies its value.
use rayon::prelude::*;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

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
        blake3::Hash::from_bytes(self.0).to_hex()[..8].to_owned()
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
        self.fingerprint.hash(state);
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
        // An unfinished entry has zero weight. Never evict an in-flight job.
        while self.bytes > budget {
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, e)| e.bytes > 0)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k)
            else {
                break;
            };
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
    pub fn evaluate<T: Data>(&self, port: &Port<T>, superseded: &AtomicBool) -> Result<Evaluation<T>> {
        let run = Run {
            engine: self,
            superseded,
            events: Mutex::default(),
            outputs: Mutex::default(),
        };
        let value = port.get(&run)?;
        Ok(Evaluation {
            value,
            events: run.events.into_inner().unwrap(),
            outputs: run.outputs.into_inner().unwrap(),
        })
    }
}
struct Run<'a> {
    engine: &'a Engine,
    superseded: &'a AtomicBool,
    events: Mutex<HashMap<u64, Event>>,
    outputs: Mutex<HashMap<u64, Erased>>,
}

pub struct Evaluation<T> {
    pub value: Artifact<T>,
    pub events: HashMap<u64, Event>,
    outputs: HashMap<u64, Erased>,
}
impl<T> Evaluation<T> {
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
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let node = Arc::new(Node {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name,
            settings,
            inputs,
        });
        Self {
            node,
            eval: Arc::new(eval),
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
        Port::new(
            S::NAME,
            stage.settings(),
            vec![input.node.clone()],
            move |run, node| {
                let value = input.get(run)?;
                if run.superseded.load(Ordering::Relaxed) {
                    return Err("Request superseded".into());
                }
                let key = Fingerprint::of(&(std::any::type_name::<S>(), S::VERSION, &stage, &value));
                let id = (TypeId::of::<S>(), key);
                let slot = run.engine.cache.lock().unwrap().slot(id);
                let mut action = if slot.get().is_some() {
                    Action::Reused
                } else {
                    Action::Joined
                };
                let start = Instant::now();
                let result = slot.get_or_init(|| {
                    action = Action::Computed;
                    stage.run(&value).map(|v| Arc::new(Artifact::new(v)) as Erased)
                });
                let output = result
                    .as_ref()
                    .map(|v| v.downcast_ref::<Artifact<S::Output>>().unwrap());
                if action == Action::Computed {
                    let bytes = output.as_ref().ok().map(|o| S::bytes(o));
                    run.engine
                        .cache
                        .lock()
                        .unwrap()
                        .finish(id, bytes, run.engine.budget);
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
                let mut events = run.events.lock().unwrap();
                let replace = events.get(&node.id).is_none_or(|old| match old.action {
                    Action::Computed => false,
                    Action::Joined => action == Action::Computed,
                    Action::Reused => true,
                });
                if replace {
                    events.insert(node.id, event);
                }
                Ok(output.clone())
            },
        )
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
                ports
                    .par_iter()
                    .map(|p| p.get(run))
                    .collect::<Result<Vec<_>>>()
                    .map(Artifact::new)
            },
        )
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
            out.events[&port.node.id].action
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
            assert_ne!(out.events[&shared.node.id].action, Action::Computed);
            // The abandoned branch never reached its second stage.
            let retry = engine.evaluate(&stale, &AtomicBool::new(false)).unwrap();
            assert_eq!(retry.events[&stale.node.id].action, Action::Computed);
            assert_eq!(retry.events[&shared.node.id].action, Action::Reused);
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
