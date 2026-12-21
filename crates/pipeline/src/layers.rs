//! An indexed port is one logical node. Requesting it creates values only
//! for the addresses reached from the request, including bounded neighbours.
use super::{Arc, Artifact, Data, Dependency, Erased, Node, Ordering, Port, Result, Run, Stage};
use rayon::prelude::*;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range, RangeInclusive};

/// Zero-based address on a schedule. It is not part of a stage key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub usize);

/// Physical top heights, in integer micrometres above the build plane.
/// Keeping this outside the individual artifacts permits reuse at different Z.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LayerSchedule(Arc<[u64]>);

impl LayerSchedule {
    pub fn new(tops_um: Vec<u64>) -> Result<Self> {
        if tops_um.first() == Some(&0) || tops_um.windows(2).any(|p| p[0] >= p[1]) {
            return Err("Layer tops must be positive and strictly increasing".into());
        }
        Ok(Self(tops_um.into()))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn span_um(&self, id: LayerId) -> Option<Range<u64>> {
        let top = *self.0.get(id.0)?;
        let bottom = id.0.checked_sub(1).map_or(0, |i| self.0[i]);
        Some(bottom..top)
    }
}

/// A materialized stack can come from one batched calculation or from
/// independently computed artifacts. Its order and physical schedule matter
/// for the full result, even if every layer has identical geometry.
pub struct LayerStack<T> {
    schedule: LayerSchedule,
    layers: Vec<Artifact<T>>,
}
impl<T> LayerStack<T> {
    pub fn new(schedule: LayerSchedule, layers: Vec<Artifact<T>>) -> Result<Self> {
        if layers.len() != schedule.len() {
            return Err("Layer count differs from the schedule".into());
        }
        Ok(Self { schedule, layers })
    }
    pub fn schedule(&self) -> &LayerSchedule {
        &self.schedule
    }
    pub fn at(&self, id: LayerId) -> Option<&Artifact<T>> {
        self.layers.get(id.0)
    }
}
impl<T> Deref for LayerStack<T> {
    type Target = [Artifact<T>];
    fn deref(&self) -> &Self::Target {
        &self.layers
    }
}
impl<T> Hash for LayerStack<T> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.schedule.hash(h);
        self.layers.hash(h);
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Boundary {
    /// Preserve the slot for each missing neighbour as None.
    Empty,
    /// Fail if any requested neighbour is beyond the schedule.
    RequireFull,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    first: i32,
    last: i32,
    pub boundary: Boundary,
}
impl WindowSpec {
    pub fn new(offsets: RangeInclusive<i32>, boundary: Boundary) -> Result<Self> {
        if offsets.is_empty() {
            return Err("Reversed layer window".into());
        }
        let (first, last) = offsets.into_inner();
        Ok(Self {
            first,
            last,
            boundary,
        })
    }
    pub fn offsets(self) -> RangeInclusive<i32> {
        self.first..=self.last
    }
    /// Real input indices, excluding empty padding.
    pub fn inputs(self, output: LayerId, len: usize) -> Range<usize> {
        self.interval(output, len, false)
    }
    /// Candidate output indices for an edit to one input. No reverse edges
    /// are allocated, and actual reuse still depends on the content hashes.
    pub fn affected(self, input: LayerId, len: usize) -> Range<usize> {
        self.interval(input, len, true)
    }
    fn interval(self, index: LayerId, len: usize, reverse: bool) -> Range<usize> {
        if index.0 >= len {
            return 0..0;
        }
        let (a, b) = (i128::from(self.first), i128::from(self.last));
        let (a, b) = if reverse { (-b, -a) } else { (a, b) };
        let bound = |delta: i128| (index.0 as i128 + delta).clamp(0, len as i128) as usize;
        bound(a)..bound(b + 1)
    }
}

/// Store only the contiguous part inside the schedule. The declared offsets
/// and position of the first real value distinguish padding from empty data.
pub struct Window<T> {
    offsets: RangeInclusive<i32>,
    first_real: i32,
    values: Vec<Artifact<T>>,
}
impl<T> Hash for Window<T> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.offsets.hash(h);
        self.first_real.hash(h);
        self.values.hash(h);
    }
}
impl<T> Window<T> {
    pub fn offsets(&self) -> RangeInclusive<i32> {
        self.offsets.clone()
    }
    /// Real input values, in increasing offset order, without padding.
    pub fn present(&self) -> &[Artifact<T>] {
        &self.values
    }
    pub fn at(&self, offset: i32) -> Option<&Artifact<T>> {
        let ix = usize::try_from(i64::from(offset) - i64::from(self.first_real)).ok()?;
        self.values.get(ix)
    }
}

type Schedule = dyn Fn(&Run) -> Result<LayerSchedule> + Send + Sync;
type Read<T> = dyn Fn(&Run, &Arc<Node>, &LayerSchedule, LayerId) -> Result<Artifact<T>> + Send + Sync;

pub struct LayerPort<T> {
    pub node: Arc<Node>,
    schedule: Arc<Schedule>,
    read: Arc<Read<T>>,
}
impl<T> Clone for LayerPort<T> {
    fn clone(&self) -> Self {
        Self {
            node: self.node.clone(),
            schedule: self.schedule.clone(),
            read: self.read.clone(),
        }
    }
}

impl<T: Data> Port<LayerStack<T>> {
    pub fn layers(&self) -> LayerPort<T> {
        self.project_layers(|stack| stack)
    }
}

impl<B: Data> Port<B> {
    /// Split a batched stage without copying or rehashing its geometry.
    pub fn project_layers<T: Data>(&self, stack: fn(&B) -> &LayerStack<T>) -> LayerPort<T> {
        let schedule = self.clone();
        let data = self.clone();
        LayerPort {
            node: Node::new(
                self.node.name,
                String::new(),
                vec![self.node.clone()],
                Dependency::Batch,
            ),
            schedule: Arc::new(move |r| Ok(stack(&*schedule.get(r)?).schedule.clone())),
            read: Arc::new(move |r, _, _, id| Ok(stack(&*data.get(r)?)[id.0].clone())),
        }
    }
}

impl<T: Data> LayerPort<T> {
    fn get(&self, run: &Run, schedule: &LayerSchedule, id: LayerId) -> Result<Artifact<T>> {
        if run.superseded.load(Ordering::Relaxed) {
            return Err("Request superseded".into());
        }
        if id.0 >= schedule.len() {
            return Err(format!(
                "Layer {} outside schedule of {} layers",
                id.0,
                schedule.len()
            ));
        }
        // Neighbouring windows and branches may visit the same address.
        // Never hold the map lock while following an edge.
        let slot = run
            .layers
            .lock()
            .unwrap()
            .entry(self.node.address(Some(id)))
            .or_default()
            .clone();
        let erased = slot
            .get_or_init(|| (self.read)(run, &self.node, schedule, id).map(|a| Arc::new(a) as Erased))
            .as_ref()
            .map_err(Clone::clone)?;
        Ok(erased.downcast_ref::<Artifact<T>>().unwrap().clone())
    }
    pub fn map<S: Stage<Input = T>>(&self, stage: S) -> LayerPort<S::Output> {
        let input = self.clone();
        LayerPort {
            node: Node::new(
                S::NAME,
                stage.settings(),
                vec![self.node.clone()],
                Dependency::SameLayer,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, node, s, id| r.compute(node, Some(id), &stage, &input.get(r, s, id)?)),
        }
    }
    /// Select a typed stage by layer. Only the selected stage's effective
    /// settings enter the key, so editing layer zero leaves other layers hot.
    pub fn map_first<S: Stage<Input = T>>(&self, first: S, rest: S) -> LayerPort<S::Output> {
        let input = self.clone();
        let mut settings = rest.settings();
        if first.settings() != settings {
            settings.push_str(&format!(" · first layer {}", first.settings()));
        }
        LayerPort {
            node: Node::new(S::NAME, settings, vec![self.node.clone()], Dependency::SameLayer),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, node, s, id| {
                let stage = if id.0 == 0 { &first } else { &rest };
                r.compute(node, Some(id), stage, &input.get(r, s, id)?)
            }),
        }
    }
    /// Apply a same-type transform at schedule index zero. Later layers
    /// forward the original artifact, without new stage keys or copies.
    pub fn map_first_only<S: Stage<Input = T, Output = T>>(&self, first: S) -> Self {
        let input = self.clone();
        LayerPort {
            node: Node::new(
                S::NAME,
                first.settings(),
                vec![self.node.clone()],
                Dependency::SameLayer,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, node, s, id| {
                let source = input.get(r, s, id)?;
                if id.0 == 0 {
                    r.compute(node, Some(id), &first, &source)
                } else {
                    Ok(source)
                }
            }),
        }
    }
    /// Ordered state along a layer schedule. A request at N pulls at most
    /// the prefix through N. Cache keys contain only the current input and
    /// the projected state, so equal states can rejoin a cached suffix.
    pub fn scan<C: Data, S: Stage<Input = (Artifact<T>, Artifact<C>)>>(
        &self,
        initial: Artifact<C>,
        stage: S,
        next: fn(&S::Output) -> &Artifact<C>,
    ) -> LayerPort<S::Output> {
        let input = self.clone();
        LayerPort {
            node: Node::new(
                S::NAME,
                stage.settings(),
                vec![self.node.clone()],
                Dependency::Scan,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, node, s, id| {
                // The caller already owns the slot at id. Walk backwards
                // to the nearest completed predecessor, then publish the
                // missing prefix in order. Never recurse on the layer count.
                let mut missing = Vec::new();
                let mut state = initial.clone();
                for i in (0..id.0).rev() {
                    let slot = r
                        .layers
                        .lock()
                        .unwrap()
                        .entry(node.address(Some(LayerId(i))))
                        .or_default()
                        .clone();
                    if let Some(value) = slot.get() {
                        let output = value.as_ref().map_err(Clone::clone)?;
                        state = next(output.downcast_ref::<Artifact<S::Output>>().unwrap()).clone();
                        break;
                    }
                    missing.push((LayerId(i), slot));
                }
                let compute = |at, state| {
                    let pair = Artifact::new((input.get(r, s, at)?, state));
                    r.compute(node, Some(at), &stage, &pair)
                };
                for (at, slot) in missing.into_iter().rev() {
                    let output = slot
                        .get_or_init(|| compute(at, state).map(|a| Arc::new(a) as Erased))
                        .as_ref()
                        .map_err(Clone::clone)?;
                    state = next(output.downcast_ref::<Artifact<S::Output>>().unwrap()).clone();
                }
                compute(id, state)
            }),
        }
    }

    /// Project only the content needed by a downstream layer key. Like
    /// Port::derive, this adapter does no cached computation of its own.
    pub fn derive<U: Data + Hash>(
        &self,
        label: &'static str,
        project: impl Fn(&T) -> U + Send + Sync + 'static,
    ) -> LayerPort<U> {
        self.derive_with_settings(label, String::new(), project)
    }

    /// Show the available settings on a projection. Only the values
    /// selected by the projection enter the downstream layer key.
    pub fn derive_with_settings<U: Data + Hash>(
        &self,
        label: &'static str,
        settings: String,
        project: impl Fn(&T) -> U + Send + Sync + 'static,
    ) -> LayerPort<U> {
        let input = self.clone();
        LayerPort {
            node: Node::new(
                label,
                settings,
                vec![self.node.clone()],
                Dependency::SameLayer,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, _, s, id| Ok(Artifact::new(project(&*input.get(r, s, id)?)))),
        }
    }
    pub fn select<U: Data>(&self, label: &'static str, field: fn(&T) -> &Artifact<U>) -> LayerPort<U> {
        let input = self.clone();
        LayerPort {
            node: Node::new(
                label,
                String::new(),
                vec![self.node.clone()],
                Dependency::SameLayer,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, _, s, id| Ok(field(&*input.get(r, s, id)?).clone())),
        }
    }
    /// Make a contextual input explicit. Only the derived value (e.g. axis)
    /// enters the consuming stage key, never the entire schedule or index.
    pub fn context<U: Data + Hash>(
        &self,
        label: &'static str,
        value: impl Fn(&LayerSchedule, LayerId) -> U + Send + Sync + 'static,
    ) -> LayerPort<U> {
        LayerPort {
            node: Node::new(
                label,
                String::new(),
                vec![self.node.clone()],
                Dependency::Schedule,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |_, _, s, id| Ok(Artifact::new(value(s, id)))),
        }
    }
    pub fn zip<U: Data>(&self, other: &LayerPort<U>) -> LayerPort<(Artifact<T>, Artifact<U>)> {
        let (left, right) = (self.clone(), other.clone());
        let (a, b) = (self.schedule.clone(), other.schedule.clone());
        let schedule = if Arc::ptr_eq(&a, &b) {
            a
        } else {
            Arc::new(move |r: &Run| {
                let schedule = a(r)?;
                if schedule != b(r)? {
                    return Err("Cannot zip different layer schedules".into());
                }
                Ok(schedule)
            })
        };
        LayerPort {
            node: Node::new(
                "Pair",
                String::new(),
                vec![self.node.clone(), other.node.clone()],
                Dependency::SameLayer,
            ),
            schedule,
            read: Arc::new(move |r, _, s, id| {
                Ok(Artifact::new((left.get(r, s, id)?, right.get(r, s, id)?)))
            }),
        }
    }
    /// Pair each requested layer with the same whole artifact. Schedule
    /// queries alone never demand the shared input. Only its fingerprint
    /// and the selected layer's fingerprint enter downstream keys.
    pub fn zip_shared<U: Data>(&self, shared: &Port<U>) -> LayerPort<(Artifact<T>, Artifact<U>)> {
        let (left, right) = (self.clone(), shared.clone());
        LayerPort {
            node: Node::new(
                "Shared pair",
                String::new(),
                vec![self.node.clone(), shared.node.clone()],
                Dependency::Shared,
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, _, s, id| {
                Ok(Artifact::new((left.get(r, s, id)?, right.get(r)?)))
            }),
        }
    }
    pub fn window(&self, offsets: RangeInclusive<i32>, boundary: Boundary) -> Result<LayerPort<Window<T>>> {
        let spec = WindowSpec::new(offsets, boundary)?;
        let input = self.clone();
        Ok(LayerPort {
            node: Node::new(
                "Window",
                format!("{}..={} · {:?}", spec.first, spec.last, boundary),
                vec![self.node.clone()],
                Dependency::Window(spec),
            ),
            schedule: self.schedule.clone(),
            read: Arc::new(move |r, _, s, id| {
                let indices = spec.inputs(id, s.len());
                let width = i64::from(spec.last) - i64::from(spec.first) + 1;
                if boundary == Boundary::RequireFull && indices.len() as i64 != width {
                    return Err("Window extends beyond the layer schedule".into());
                }
                // A fully padded window has no position-dependent input.
                let first_real = if indices.is_empty() {
                    0
                } else {
                    (indices.start as i128 - id.0 as i128) as i32
                };
                let values = indices
                    .map(|i| input.get(r, s, LayerId(i)))
                    .collect::<Result<_>>()?;
                Ok(Artifact::new(Window {
                    offsets: spec.offsets(),
                    first_real,
                    values,
                }))
            }),
        })
    }
    /// Read one layer if it exists. An empty schedule has no contact layer.
    /// Errors evaluating an existing layer still propagate.
    pub fn get_optional(&self, id: LayerId) -> Port<Option<Artifact<T>>> {
        let input = self.clone();
        Port::with_dependency(
            "Optional layer",
            id.0.to_string(),
            vec![self.node.clone()],
            Dependency::At(id),
            move |r, _| {
                let schedule = (input.schedule)(r)?;
                let value = (id.0 < schedule.len())
                    .then(|| input.get(r, &schedule, id))
                    .transpose()?;
                Ok(Artifact::new(value))
            },
        )
    }

    pub fn at(&self, id: LayerId) -> Port<T> {
        let input = self.clone();
        Port::with_dependency(
            "Layer",
            id.0.to_string(),
            vec![self.node.clone()],
            Dependency::At(id),
            move |r, _| input.get(r, &(input.schedule)(r)?, id),
        )
    }
    fn collect(&self, r: &Run, s: &LayerSchedule, range: Range<usize>) -> Result<Vec<Artifact<T>>> {
        if range.start > range.end || range.end > s.len() {
            return Err("Invalid layer range".into());
        }
        range
            .into_par_iter()
            .map(|i| self.get(r, s, LayerId(i)))
            .collect()
    }
    /// Evaluate only the requested half-open range, preserving stack order.
    pub fn range(&self, range: Range<usize>) -> Port<Vec<Artifact<T>>> {
        let input = self.clone();
        Port::with_dependency(
            "Range",
            format!("{range:?}"),
            vec![self.node.clone()],
            Dependency::Range {
                start: range.start,
                end: range.end,
            },
            move |r, _| {
                input
                    .collect(r, &(input.schedule)(r)?, range.clone())
                    .map(Artifact::new)
            },
        )
    }
    pub fn all(&self) -> Port<LayerStack<T>> {
        let input = self.clone();
        Port::with_dependency(
            "Stack",
            String::new(),
            vec![self.node.clone()],
            Dependency::AllLayers,
            move |r, _| {
                let schedule = (input.schedule)(r)?;
                let layers = input.collect(r, &schedule, 0..schedule.len())?;
                LayerStack::new(schedule, layers).map(Artifact::new)
            },
        )
    }
}
