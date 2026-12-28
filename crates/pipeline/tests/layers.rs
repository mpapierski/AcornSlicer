use pipeline::{
    Action, Address, Artifact, Behind, Boundary, Data, Dependency, Engine, Evaluation, LayerId, LayerPort,
    LayerSchedule, LayerStack, Port, Result, Stage, Window, WindowSpec,
};
use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn data(values: impl IntoIterator<Item = i32>, step: u64) -> LayerPort<i32> {
    let layers: Vec<_> = values.into_iter().map(Artifact::new).collect();
    let schedule = LayerSchedule::new((1..=layers.len() as u64).map(|i| i * step).collect()).unwrap();
    Port::source(
        "Numbers",
        Artifact::new(LayerStack::new(schedule, layers).unwrap()),
    )
    .layers()
}

#[derive(Hash)]
struct Double;
impl Stage for Double {
    type Input = i32;
    type Output = i32;
    const NAME: &'static str = "Double";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, n: &i32) -> Result<i32> {
        Ok(n * 2)
    }
    fn bytes(_: &i32) -> usize {
        4
    }
}

#[derive(Hash)]
struct Sum;
impl Stage for Sum {
    type Input = Window<i32>;
    type Output = i32;
    const NAME: &'static str = "Sum";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, w: &Window<i32>) -> Result<i32> {
        Ok(w.present().iter().map(|n| **n).sum())
    }
    fn bytes(_: &i32) -> usize {
        4
    }
}

#[test]
fn shared_pair_is_lazy_and_keyed_by_both_contents() {
    let engine = Engine::new(1 << 20);
    let layers = data([2, 4, 4, 7], 200).map(Double);
    let shared = Port::source("Shared", Artifact::new(3)).then(Double);
    let pair = layers.zip_shared(&shared);
    assert_eq!(pair.node.dependency, Dependency::Shared);
    let empty = engine.evaluate(&pair.range(0..0), &ACTIVE).unwrap();
    assert!(empty.output(&shared).is_none());
    let one = engine.evaluate(&pair.at(LayerId(2)), &ACTIVE).unwrap();
    assert_eq!((*one.value.0, *one.value.1), (8, 6));
    assert_eq!(one.stats(&layers.node).logical, 1);
    assert_eq!(one.stats(&shared.node).computed, 1);
    assert_eq!(one.output(&shared).map(|a| **a), Some(6));

    let all = engine.evaluate(&pair.all(), &ACTIVE).unwrap();
    assert_eq!(all.stats(&shared.node).reused, 1);
    assert_eq!(all.value[1].fingerprint(), one.value.fingerprint());
    assert_ne!(all.value[0].fingerprint(), one.value.fingerprint());
    let changed = layers.zip_shared(&Port::source("Shared", Artifact::new(9)));
    let other = engine.evaluate(&changed.at(LayerId(2)), &ACTIVE).unwrap();
    assert_ne!(other.value.fingerprint(), one.value.fingerprint());
}

#[test]
fn sources_are_the_runs_behind_projections() {
    let engine = Engine::new(1 << 20);
    let doubles = data(0..9, 200).map(Double);
    let shared = Port::source("Shared", Artifact::new(3)).then(Double);
    let near = doubles.derive("Next", |n| n + 1).window(-1..=1, Boundary::Empty).unwrap();
    let sums = near.zip_shared(&shared).derive("Near", |(near, _)| near.at(0).map_or(0, |n| **n));
    let sums = sums.map(Double);
    let run = engine.evaluate(&sums.all(), &ACTIVE).unwrap();
    let mut found = run.sources(&sums.node, Some(LayerId(4)));
    found.sort_by_key(|address| (address.node, address.layer));
    let mut expected: Vec<_> = (3..=5).map(|i| doubles.node.address(Some(LayerId(i)))).collect();
    expected.push(shared.node.address(None));
    assert_eq!(found, expected);
    // The first layer has only one neighbour.
    assert_eq!(run.sources(&sums.node, Some(LayerId(0))).len(), 3);
    assert!(run.sources(&doubles.node, Some(LayerId(4))).is_empty());
}

/// All layers, or numbers, from one run.
#[derive(Hash)]
struct Stack;
impl Stage for Stack {
    type Input = i32;
    type Output = LayerStack<i32>;
    const NAME: &'static str = "Stack";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, n: &i32) -> Result<LayerStack<i32>> {
        let schedule = LayerSchedule::new((1..=*n as u64).collect())?;
        LayerStack::new(schedule, (0..*n).map(Artifact::new).collect())
    }
    fn bytes(_: &LayerStack<i32>) -> usize {
        4
    }
}

#[test]
fn sources_are_exact_at_the_top_and_for_whole_inputs() {
    let engine = Engine::new(1 << 20);
    let stack = Port::source("Count", Artifact::new(5)).then(Stack);
    let doubles = stack.layers().map(Double);
    let layer = |node: &pipeline::Node, i| node.address(Some(LayerId(i)));
    for offsets in [-1..=1, -1..=i32::MAX] {
        let sums = doubles.window(offsets, Boundary::Empty).unwrap().map(Sum);
        let run = engine.evaluate(&sums.all(), &ACTIVE).unwrap();
        // Nothing is above the last layer, not even the stage that made all layers.
        let mut found = run.sources(&sums.node, Some(LayerId(4)));
        found.sort_by_key(|address| address.layer);
        assert_eq!(found, [layer(&doubles.node, 3), layer(&doubles.node, 4)]);
    }
    let run = engine.evaluate(&doubles.all(), &ACTIVE).unwrap();
    assert_eq!(run.sources(&doubles.node, Some(LayerId(4))), [stack.node.address(None)]);

    // Only the first layer has a run of its own. The others are still those of the input.
    let changed = doubles.map_first_only(Double);
    let all = changed.all();
    let run = engine.evaluate(&all, &ACTIVE).unwrap();
    let mut found = run.sources(&all.node, None);
    found.sort_by_key(|address| (address.node, address.layer));
    let mut expected: Vec<_> = (1..5).map(|i| layer(&doubles.node, i)).collect();
    expected.push(layer(&changed.node, 0));
    assert_eq!(found, expected);

    // Each step of a scan reads the one run that made all items.
    let items = Port::source("Count", Artifact::new(4)).then(Items);
    let sums = items.scan_items(0, Add, |sum| *sum);
    let run = engine.evaluate(&sums, &ACTIVE).unwrap();
    assert_eq!(run.sources(&sums.node, Some(LayerId(3))), [items.node.address(None)]);
}

/// Numbers that are not layers.
#[derive(Hash)]
struct Items;
impl Stage for Items {
    type Input = i32;
    type Output = Vec<Artifact<i32>>;
    const NAME: &'static str = "Items";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, n: &i32) -> Result<Vec<Artifact<i32>>> {
        Ok((0..*n).map(Artifact::new).collect())
    }
    fn bytes(_: &Vec<Artifact<i32>>) -> usize {
        4
    }
}

#[derive(Hash)]
struct Add;
impl Stage for Add {
    type Input = (Artifact<i32>, Artifact<i32>);
    type Output = i32;
    const NAME: &'static str = "Add";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, (a, b): &Self::Input) -> Result<i32> {
        Ok(**a + **b)
    }
    fn bytes(_: &i32) -> usize {
        4
    }
}

type Both = (Artifact<LayerStack<i32>>, Artifact<Vec<Artifact<i32>>>);

/// Stages that read others layer by layer, up to a layer, around it and as a whole.
fn many_ways_to_read(layers: usize) -> Evaluation<Both> {
    let doubles = data(std::iter::repeat_n(1, layers), 200).map(Double);
    let first = doubles.context("First", |_, id| i32::from(id.0 == 0));
    let placed = doubles.zip(&first).derive("Placed", |(n, first)| **n + **first).map(Double);
    let below = placed.scan(Artifact::new(0), RunningSum, |v| &v.sum).select("Sum", |v| &v.sum);
    let above = below.window(0..=i32::MAX, Boundary::Empty).unwrap().map(Sum);
    let near = above.map_first_only(Double).window(-1..=2, Boundary::Empty).unwrap().map(Sum);
    let total = near.all().derive("Total", |all| all.iter().map(|n| **n / 9).sum::<i32>()).then(Double);
    let top = near.at(LayerId(layers - 1)).zip(&total).derive("Top", |(a, b)| **a / 9 + **b / 9);
    let layers = near.zip_shared(&top).derive("Shared", |(n, top)| **n / 9 + **top / 9).map(Double);
    let list = doubles.all().derive("List", |all| all.to_vec());
    let steps = list.scan_items(0, Add, |sum| *sum).map_items(Double);
    Engine::new(1 << 24).evaluate(&layers.all().zip(&steps), &ACTIVE).unwrap()
}

type Runs = HashSet<Address>;

#[test]
fn behind_joins_the_answers_of_all_sources() {
    let run = many_ways_to_read(37);
    let join = |all: &mut Runs, other: &Runs| all.extend(other);
    let (mut near, mut far) = (Behind::new(&run, join), Behind::new(&run, join));
    for (&at, event) in &run.events {
        let sources = run.sources(&event.node, at.layer).into_iter().collect::<Runs>();
        assert_eq!(near.sources(&event.node, at.layer, &|_, source| [source].into()), sources, "{at:?}");
        // The answer of a run can depend on the runs behind it.
        let (mut all, mut open) = (Runs::from([at]), vec![at]);
        while let Some(at) = open.pop() {
            let sources = run.sources(&run.events[&at].node, at.layer);
            open.extend(sources.into_iter().filter(|&source| all.insert(source)));
        }
        assert_eq!(far.run(at, &|far, at| with_all_behind(&run, far, at)), all, "{at:?}");
    }
}

fn with_all_behind(run: &Evaluation<Both>, behind: &mut Behind<Both, Runs>, at: Address) -> Runs {
    let ask = |behind: &mut Behind<_, _>, at| with_all_behind(run, behind, at);
    let mut all = behind.sources(&run.events[&at].node, at.layer, &ask);
    all.insert(at);
    all
}

/// Four times as many layers make all lists of sources together 16 times as long.
#[test]
fn work_behind_all_runs_follows_the_number_of_layers() {
    thread_local!(static JOINS: Cell<usize> = const { Cell::new(0) });
    let work = |layers| {
        let run = many_ways_to_read(layers);
        let mut behind = Behind::new(&run, |any: &mut bool, other| {
            JOINS.set(JOINS.get() + 1);
            *any |= other;
        });
        JOINS.set(0);
        let mut listed = 0;
        for (at, event) in &run.events {
            let sources = run.sources(&event.node, at.layer).len();
            assert_eq!(behind.sources(&event.node, at.layer, &|_, _| true), sources > 0);
            listed += sources;
        }
        (JOINS.get(), listed)
    };
    let (few, many) = (work(100), work(400));
    assert!(many.1 > 14 * few.1, "{few:?} {many:?}");
    assert!(many.0 < 5 * few.0, "{few:?} {many:?}");
}

#[test]
fn one_requested_output_only_pulls_its_window() {
    let engine = Engine::new(1 << 20);
    let doubles = data(0..100, 200).map(Double);
    let inputs = doubles.window(-2..=3, Boundary::Empty).unwrap();
    let sums = inputs.map(Sum);
    let one = sums.at(LayerId(42));
    assert_eq!(one.node.dependency, Dependency::At(LayerId(42)));
    let result = engine.evaluate(&one, &ACTIVE).unwrap();
    assert_eq!(*result.value, (40..=45).sum::<i32>() * 2);
    assert_eq!(result.stats(&doubles.node).logical, 6);
    assert_eq!(result.stats(&sums.node).logical, 1);
    for i in 0..100 {
        assert_eq!(
            result.layer_output(&doubles, LayerId(i)).is_some(),
            (40..=45).contains(&i)
        );
    }
    let Dependency::Window(spec) = inputs.node.dependency else {
        panic!()
    };
    assert_eq!(spec.inputs(LayerId(42), 100), 40..46);
    assert_eq!(spec.affected(LayerId(45), 100), 42..48);
    let selection = sums.range(42..45);
    assert_eq!(
        selection.node.dependency,
        Dependency::Range { start: 42, end: 45 }
    );
    let range = engine.evaluate(&selection, &ACTIVE).unwrap();
    assert_eq!(range.stats(&doubles.node).logical, 8);
    assert_eq!(range.stats(&doubles.node).computed, 2);
    assert_eq!(range.stats(&sums.node).computed, 2);
    assert_eq!(
        range.value.iter().map(|n| **n).collect::<Vec<_>>(),
        [510, 522, 534]
    );
}

#[test]
fn large_windows_store_only_real_inputs_and_hash_their_relative_positions() {
    let engine = Engine::new(4096);
    let port = data([3, 5], 200);
    let wide = port.window(i32::MIN..=i32::MAX, Boundary::Empty).unwrap().all();
    assert_eq!(wide.node.dependency, Dependency::AllLayers);
    let out = engine.evaluate(&wide, &ACTIVE).unwrap();
    let a = &out.value[0];
    let b = &out.value[1];
    assert_eq!(a.present().len(), 2);
    assert_eq!(a.offsets(), i32::MIN..=i32::MAX);
    assert!(a.at(i32::MIN).is_none());
    assert!(b.at(i32::MAX).is_none());
    assert_eq!(**a.at(1).unwrap(), 5);
    assert_eq!(**b.at(-1).unwrap(), 3);
    assert_ne!(a.fingerprint(), b.fingerprint());
    let small = port.window(0..=1, Boundary::Empty).unwrap();
    let exact = engine.evaluate(&small.at(LayerId(0)), &ACTIVE).unwrap();
    assert_ne!(a.fingerprint(), exact.value.fingerprint());
}

#[test]
fn padding_preserves_order_and_missing_is_distinct_from_zero() {
    let engine = Engine::new(4096);
    let input = data([0, 0, 0], 200);
    let windows = input.window(-1..=1, Boundary::Empty).unwrap();
    let out = engine.evaluate(&windows.all(), &ACTIVE).unwrap();
    let stack = &out.value;
    assert_eq!(stack.schedule().span_um(LayerId(1)), Some(200..400));
    assert!(stack[0].at(-1).is_none());
    assert_eq!(**stack[0].at(0).unwrap(), 0);
    assert!(stack[2].at(1).is_none());
    assert_ne!(stack[0].fingerprint(), stack[1].fingerprint());
    assert_ne!(stack[0].fingerprint(), stack[2].fingerprint());
    let strict = input.window(-1..=1, Boundary::RequireFull).unwrap();
    assert!(engine.evaluate(&strict.at(LayerId(0)), &ACTIVE).is_err());
    assert!(engine.evaluate(&strict.at(LayerId(1)), &ACTIVE).is_ok());
    let reverse = std::ops::RangeInclusive::new(1, -1);
    assert!(input.window(reverse, Boundary::Empty).is_err());
}

#[test]
fn warm_edit_affects_exactly_the_reverse_window() {
    let engine = Engine::new(1 << 20);
    let port = |delta| {
        data((0..100).map(|i| if i == 45 { i + delta } else { i }), 200)
            .map(Double)
            .window(0..=3, Boundary::Empty)
            .unwrap()
            .map(Sum)
    };
    let _ = engine.evaluate(&port(0).all(), &ACTIVE).unwrap();
    let edited = port(1000);
    let run = engine.evaluate(&edited.all(), &ACTIVE).unwrap();
    let spec = WindowSpec::new(0..=3, Boundary::Empty).unwrap();
    let affected = spec.affected(LayerId(45), 100);
    assert_eq!(affected, 42..46);
    for i in 0..100 {
        assert_eq!(
            run.event(&edited.node, Some(LayerId(i))).unwrap().action == Action::Computed,
            affected.contains(&i)
        );
    }
    let restored = engine.evaluate(&port(0).all(), &ACTIVE).unwrap();
    assert!(restored.events.values().all(|e| e.action == Action::Reused));
}

/// An object can lose layers at both ends. The others keep their ids, but not their neighbours.
#[test]
fn layers_that_are_left_out_are_no_neighbours_and_change_no_key() {
    let engine = Engine::new(1 << 20);
    let whole = data(1..=6, 200).map(Double);
    let sums = |ids| {
        let some = whole.only(&Port::source("Layers", Artifact::new(ids)));
        (some.window(-1..=1, Boundary::Empty).unwrap().map(Sum), some)
    };
    let (sum, some) = sums(2..5);
    assert_eq!(some.node.dependency, Dependency::Shared);
    let out = engine.evaluate(&sum.all(), &ACTIVE).unwrap();
    assert_eq!(out.value.iter().map(|n| **n).collect::<Vec<_>>(), [14, 24, 18]);
    let schedule = out.value.schedule();
    assert_eq!((schedule.ids(), schedule.len()), (2..5, 3));
    assert_eq!(schedule.span_um(LayerId(1)), Some(200..400));
    assert_eq!(out.value.at(LayerId(4)).map(|n| **n), Some(18));
    assert!(out.value.at(LayerId(1)).is_none() && out.value.at(LayerId(5)).is_none());
    assert_eq!(out.stats(&whole.node).logical, 3);
    assert_eq!(out.sources(&sum.node, Some(LayerId(2))).len(), 2);

    // Layers in the middle have the same neighbours as before.
    let other = engine.evaluate(&sums(0..6).0.all(), &ACTIVE).unwrap();
    assert_eq!(other.value.at(LayerId(3)).unwrap().fingerprint(), out.value[1].fingerprint());
    assert_eq!(other.stats(&other.event(&whole.node, Some(LayerId(3))).unwrap().node).computed, 3);

    let starts = some.scan(Artifact::new(0), RunningSum, |v| &v.sum);
    let run = engine.evaluate(&starts.at(LayerId(3)), &ACTIVE).unwrap();
    assert_eq!((*run.value.sum, run.stats(&starts.node).logical), (14, 2));
    for missing in [1, 5] {
        assert!(engine.evaluate(&some.at(LayerId(missing)), &ACTIVE).is_err());
        let none = engine.evaluate(&some.get_optional(LayerId(missing)), &ACTIVE).unwrap();
        assert!(none.value.is_none());
    }
    assert!(engine.evaluate(&some.zip(&whole).all(), &ACTIVE).is_err());
    let padded = some.padded(&whole).zip(&whole).derive("Left", |(n, _)| **n);
    let out = engine.evaluate(&padded.all(), &ACTIVE).unwrap();
    assert_eq!(out.value.iter().map(|n| **n).collect::<Vec<_>>(), [0, 0, 6, 8, 10, 0]);

    let none = engine.evaluate(&sums(6..6).0.all(), &ACTIVE).unwrap();
    assert!(none.value.is_empty() && none.value.schedule().ids().is_empty());
}

#[test]
fn optional_projection_only_requests_the_selected_layer() {
    let engine = Engine::new(4096);
    let first = data([1, 2], 200).map(Double);
    let run = engine.evaluate(&first.get_optional(LayerId(0)), &ACTIVE).unwrap();
    assert_eq!(run.value.as_deref(), Some(&2));
    assert!(run.event(&first.node, Some(LayerId(0))).is_some());
    assert!(run.event(&first.node, Some(LayerId(1))).is_none());
    let edited = data([1, 9, 8], 200).map(Double);
    let reuse = engine
        .evaluate(&edited.get_optional(LayerId(0)), &ACTIVE)
        .unwrap();
    assert_eq!(run.value.fingerprint(), reuse.value.fingerprint());
    for (port, id) in [(data([], 200), 0), (data([1, 2], 200), 2)] {
        let doubled = port.map(Double);
        let missing = engine
            .evaluate(&doubled.get_optional(LayerId(id)), &ACTIVE)
            .unwrap();
        assert!(missing.value.is_none());
        assert_eq!(
            missing
                .events
                .values()
                .filter(|e| e.node.id == doubled.node.id)
                .count(),
            0
        );
    }
}

#[test]
fn invalid_requests_and_incompatible_z_schedules_are_rejected() {
    let engine = Engine::new(4096);
    let a = data([1, 2], 200);
    let b = data([1, 2], 250);
    assert!(engine.evaluate(&a.zip(&b).all(), &ACTIVE).is_err());
    assert!(engine.evaluate(&a.at(LayerId(2)), &ACTIVE).is_err());
    assert!(engine.evaluate(&a.range(1..3), &ACTIVE).is_err());
    assert!(engine.evaluate(&a.range(1..1), &ACTIVE).unwrap().value.is_empty());
    assert!(
        engine
            .evaluate(&data([], 200).all(), &ACTIVE)
            .unwrap()
            .value
            .is_empty()
    );
    assert!(LayerSchedule::new(vec![100, 100]).is_err());
    let schedule = LayerSchedule::new(vec![200, 400]).unwrap();
    assert!(LayerStack::new(schedule, vec![Artifact::new(1)]).is_err());
}

#[test]
fn reverse_and_forward_dependencies_agree_at_edges() {
    for (a, b) in [(-5, -1), (0, 0), (1, 4), (-2, 3), (i32::MIN, i32::MAX)] {
        let w = WindowSpec::new(a..=b, Boundary::Empty).unwrap();
        for i in 0..9 {
            for j in 0..9 {
                assert_eq!(
                    w.inputs(LayerId(i), 9).contains(&j),
                    w.affected(LayerId(j), 9).contains(&i)
                );
            }
        }
    }
}

#[test]
fn overlapping_requests_preserve_one_event_for_each_logical_address() {
    let stage = data([3; 500], 200).map(Double);
    let both = stage.range(0..300).zip(&stage.range(200..500));
    let out = Engine::new(4096).evaluate(&both, &ACTIVE).unwrap();
    let stats = out.stats(&stage.node);
    assert_eq!((stats.logical, stats.unique_keys, stats.computed), (500, 1, 1));
    assert_eq!(stats.joined + stats.reused, 499);
    assert_eq!(out.events.len(), 500);
    assert_eq!(out.value.0[200].fingerprint(), out.value.1[0].fingerprint());
}

#[derive(Hash)]
struct RunningSum;
#[derive(Hash)]
struct Accumulated {
    sum: Artifact<i32>,
}
impl Stage for RunningSum {
    type Input = (Artifact<i32>, Artifact<i32>);
    type Output = Accumulated;
    const NAME: &'static str = "Running sum";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, (value, prev): &Self::Input) -> Result<Accumulated> {
        if **value < 0 {
            return Err("Negative input".into());
        }
        Ok(Accumulated {
            sum: Artifact::new(if **value == 0 { 0 } else { **value + **prev }),
        })
    }
    fn bytes(_: &Accumulated) -> usize {
        size_of::<Accumulated>()
    }
}

#[test]
fn scan_pulls_the_required_prefix_and_reuses_suffix_when_state_converges() {
    let e = Engine::new(1 << 20);
    let series = |edit| data([1, edit, 3, 0, 4, 5, 6], 200).scan(Artifact::new(0), RunningSum, |v| &v.sum);
    let a = series(2);
    assert_eq!(a.node.dependency, Dependency::Scan);
    let first = e.evaluate(&a.at(LayerId(5)), &ACTIVE).unwrap();
    assert_eq!(first.stats(&a.node).logical, 6);
    assert_eq!(*first.value.sum, 9);
    assert_eq!(*first.layer_output(&a, LayerId(2)).unwrap().sum, 6);
    assert!(first.layer_output(&a, LayerId(6)).is_none());
    let b = series(10);
    let second = e.evaluate(&b.range(1..6), &ACTIVE).unwrap();
    assert_eq!(
        second.value.iter().map(|v| *v.sum).collect::<Vec<_>>(),
        [11, 14, 0, 4, 9]
    );
    assert_eq!(second.stats(&b.node).computed, 3);
    assert_eq!(second.stats(&b.node).reused, 3);
    assert!(e.evaluate(&series(-1).at(LayerId(6)), &ACTIVE).is_err());
    assert_eq!(*e.evaluate(&a.at(LayerId(6)), &ACTIVE).unwrap().value.sum, 15);
}

#[test]
fn a_scan_down_starts_at_the_last_layer_and_rejoins_the_cache() {
    let e = Engine::new(1 << 20);
    let series = |edit| data([6, 5, 0, 3, edit, 1], 200).scan_down(Artifact::new(0), RunningSum, |v| &v.sum);
    let a = series(2);
    assert_eq!(a.node.dependency, Dependency::ScanDown);
    let first = e.evaluate(&a.at(LayerId(1)), &ACTIVE).unwrap();
    assert_eq!(first.stats(&a.node).logical, 5);
    assert_eq!(*first.value.sum, 5);
    assert_eq!(*first.layer_output(&a, LayerId(3)).unwrap().sum, 6);
    assert!(first.layer_output(&a, LayerId(0)).is_none());
    let b = series(10);
    let second = e.evaluate(&b.range(0..6), &ACTIVE).unwrap();
    let sums: Vec<_> = second.value.iter().map(|v| *v.sum).collect();
    assert_eq!(sums, [11, 5, 0, 14, 11, 1]);
    // The layer with the edit, the one below, where the sum starts again, and the first, which
    // nobody asked for before.
    assert_eq!(second.stats(&b.node).computed, 4);
    assert_eq!(second.stats(&b.node).reused, 2);
    // Some layers without the others.
    let ids = Port::source("Layers", Artifact::new(1..4));
    let some = data([6, 5, 4, 3, 2, 1], 200).only(&ids);
    let some = some.scan_down(Artifact::new(0), RunningSum, |v| &v.sum);
    assert_eq!(*e.evaluate(&some.at(LayerId(1)), &ACTIVE).unwrap().value.sum, 12);
}

#[test]
fn scan_handles_long_prefixes_and_overlapping_parallel_consumers() {
    let e = Engine::new(1 << 23);
    let a = data(std::iter::repeat_n(1, 10000), 100).scan(Artifact::new(0), RunningSum, |v| &v.sum);
    let r = e.evaluate(&a.at(LayerId(9999)), &ACTIVE).unwrap();
    assert_eq!(*r.value.sum, 10000);
    let overlap = a.range(100..800).zip(&a.range(600..900));
    let r = e.evaluate(&overlap, &ACTIVE).unwrap();
    assert_eq!(r.stats(&a.node).logical, 900);
    assert_eq!(*r.value.0[699].sum, 800);
    assert_eq!(*r.value.1[299].sum, 900);
}

/// The time gives other threads a chance to take over parts of the loop.
#[derive(Hash)]
struct Slow;
impl Stage for Slow {
    type Input = i32;
    type Output = i32;
    const NAME: &'static str = "Slow";
    fn settings(&self) -> String {
        String::new()
    }
    fn run(&self, n: &i32) -> Result<i32> {
        std::thread::sleep(Duration::from_micros(200));
        Ok(*n)
    }
    fn bytes(_: &i32) -> usize {
        4
    }
}

/// Neighbours wait for the same layer, which waits for all layers of another stage. A thread
/// that computes these must not turn to one of the neighbours meanwhile.
#[test]
fn a_layer_can_read_a_whole_stage_that_reads_layers() {
    let (done, rounds) = mpsc::channel();
    std::thread::spawn(move || {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(6).build().unwrap();
        for round in 0..200 {
            let slow = data(round..round + 12, 200).map(Slow);
            let total = slow.all().derive("Total", |all| all.iter().map(|n| **n).sum::<i32>());
            let near = data([1; 9], 200)
                .zip_shared(&total)
                .derive("Sum", |(n, total)| **n + **total)
                .window(-1..=1, Boundary::Empty)
                .unwrap()
                .map(Sum);
            let stack = pool.install(|| Engine::new(1 << 20).evaluate(&near.all(), &ACTIVE)).unwrap();
            let each = 1 + 12 * round + 66;
            assert_eq!([0, 4, 8].map(|i| *stack.value[i]), [2 * each, 3 * each, 2 * each]);
            done.send(round).unwrap();
        }
    });
    for round in 0..200 {
        assert_eq!(rounds.recv_timeout(Duration::from_secs(20)), Ok(round), "deadlock");
    }
}

/// Takes the longest for the first number that it refuses.
#[derive(Hash)]
struct Below(i32);
impl Stage for Below {
    type Input = i32;
    type Output = i32;
    const NAME: &'static str = "Below";
    fn settings(&self) -> String {
        self.0.to_string()
    }
    fn run(&self, n: &i32) -> Result<i32> {
        if *n < self.0 {
            return Ok(*n);
        }
        std::thread::sleep(Duration::from_millis(if *n == self.0 { 20 } else { 1 }));
        Err(format!("{n} is too large"))
    }
    fn bytes(_: &i32) -> usize {
        4
    }
}

/// The same print has to give the same message each time, whichever thread fails first.
#[test]
fn the_first_of_several_errors_is_reported_with_any_number_of_threads() {
    fn error<T: Data>(pool: &rayon::ThreadPool, port: &Port<T>) -> Option<String> {
        pool.install(|| Engine::new(1 << 20).evaluate(port, &ACTIVE)).err()
    }
    for threads in [1, 2, 3, 8] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        for limit in [0, 40, 99] {
            let layers = data(0..100, 200).map(Below(limit));
            let numbers = (0..100).map(|n| Port::source("Number", Artifact::new(n)));
            let items = Port::gather(numbers.clone().collect()).map_items(Below(limit));
            let ports = Port::gather(numbers.map(|port| port.then(Below(limit))).collect());
            let errors = [error(&pool, &layers.all()), error(&pool, &items), error(&pool, &ports)];
            let first = Some(format!("{limit} is too large"));
            assert_eq!(errors, [0; 3].map(|_| first.clone()), "{threads} threads");
        }
        // The range has its own first one, and without an error nothing is left out.
        let layers = data(0..100, 200).map(Below(40));
        assert_eq!(error(&pool, &layers.range(60..90)).as_deref(), Some("60 is too large"));
        let good = pool.install(|| Engine::new(1 << 20).evaluate(&layers.range(0..40), &ACTIVE)).unwrap();
        assert!(good.value.iter().map(|n| **n).eq(0..40));
        assert_eq!(good.stats(&layers.node).computed, 40);
    }
}
