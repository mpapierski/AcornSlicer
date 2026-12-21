use super::*;
use crate::{Point, WallStarts};

fn stages(layers: Vec<Vec<Wall>>) -> SeamStages {
    let tops: Vec<_> = (1..=layers.len() as u64).map(|i| i * 200).collect();
    let walls = stack(
        &tops,
        layers
            .into_iter()
            .map(|loops| WallPaths { loops })
            .collect(),
    );
    // Uniform visibility and support, so only turn penalties decide.
    let regions = stack(
        &tops,
        vec![vec![rect(-20000, -20000, 60000, 60000)]; tops.len()],
    );
    build(
        &source(Mesh::new()),
        (&walls, None),
        &on_section_grid(&regions),
        Default::default(),
        0.,
        SETTINGS,
        widths(),
    )
}

fn elbow([x, y]: Point) -> Wall {
    wall(vec![
        [x - 5000, y - 5000],
        [x + 5000, y - 5000],
        [x + 5000, y],
        [x, y],
        [x, y + 5000],
        [x - 5000, y + 5000],
    ])
}

#[test]
fn interior_seed_grows_both_directions_and_stops_at_empty_layers() {
    let square = vec![wall(rect(0, 0, 5000, 5000))];
    let mut paths = vec![square.clone(); 12];
    paths[2] = vec![elbow([5000, 5000])];
    paths[6].clear();
    let stages = stages(paths);
    let engine = Engine::new(1 << 20);
    let run = engine.evaluate(&stages.targets.all(), &ACTIVE).unwrap();
    let a = run.output(&stages.alignment).unwrap();
    assert_eq!(
        a.chains,
        [SeamChain {
            layers: 0..6,
            seed_layer: LayerId(2),
            segments: 1
        }]
    );
    for (i, layer) in a.layers.iter().enumerate() {
        if i == 6 {
            assert!(layer.is_empty() && run.value[i].is_empty());
            continue;
        }
        let s = run.layer_output(&stages.scores, LayerId(i)).unwrap();
        let seam = layer[0];
        assert_eq!(seam.position_mm, s.position_mm(seam.candidate));
        if i < 6 {
            assert_eq!(seam.chain, Some(0));
            assert_eq!(run.value[i][0], [5000, 5000]);
            assert_eq!(seam.candidate == s.winners[0], i == 2);
        } else {
            assert_eq!(seam.chain, None);
            assert_eq!(seam.candidate, s.winners[0]);
            assert_eq!(run.value[i][0], [0, 0]);
        }
    }
}

#[test]
fn alternative_winner_reaches_more_layers_and_bad_midpoint_yields_to_best_nearby() {
    let evaluate = |paths| {
        let s = stages(paths);
        Engine::new(1 << 20)
            .evaluate(&s.alignment, &ACTIVE)
            .unwrap()
            .value
    };
    let mut paths = vec![vec![wall(rect(0, 0, 2000, 2000))]; 6];
    paths[0] = vec![elbow([5000, 5000])];
    paths[1] = vec![wall(rect(0, 0, 5000, 5000))];
    let a = evaluate(paths);
    assert_eq!(a.chains[0].seed_layer, LayerId(1));
    assert_eq!(a.chains[0].layers, 0..6);
    assert!(a.layers.iter().all(|l| l[0].position_mm[..2] == [0., 0.]));

    // The projected point on layer one is exactly its bottom midpoint.
    // Both corners are equally good, within four widths. Studio visits
    // the left corner first even if the ring starts on the right.
    let mut paths = vec![vec![wall(rect(0, 0, 2400, 5000))]; 6];
    paths[0] = vec![elbow([1200, 0])];
    let a = evaluate(paths);
    assert_eq!(a.chains[0].seed_layer, LayerId(0));
    assert_eq!(a.layers[0][0].position_mm[..2], [1.2, 0.]);
    assert!(a.layers[1..].iter().all(|l| l[0].candidate == 0));

    let mut ring = rect(0, 0, 2400, 5000);
    ring.rotate_left(1);
    let mut paths = vec![vec![wall(ring)]; 6];
    paths[0] = vec![elbow([1200, 0])];
    let a = evaluate(paths);
    assert!(a.layers[1..].iter().all(|l| l[0].candidate == 6));
}

#[test]
fn holes_and_separate_islands_keep_their_own_targets_and_insets_reach_recesses() {
    let hole = |offset: i64| {
        let mut ring = rect(2000 - offset, 2000 - offset, 5000 + offset, 5000 + offset);
        ring.reverse();
        wall(ring)
    };
    let outer = wall(vec![
        [0, 0],
        [20000, 0],
        [20000, 10000],
        [10000, 10000],
        [10000, 20000],
        [0, 20000],
    ]);
    let mut inner = wall(vec![
        [400, 400],
        [19600, 400],
        [19600, 9600],
        [9600, 9600],
        [9600, 19600],
        [400, 19600],
    ]);
    inner.depth = 1;
    let mut inset = hole(400);
    inset.depth = 1;
    let island = wall(rect(30000, 0, 30100, 100));
    let loops = vec![outer, inner, hole(0), inset, island];
    // Exchange wall indices and remove one island before the top layer.
    let mut layers = vec![loops.clone(); 7];
    layers[2][0].points.rotate_left(3); // recess at start, previous wraps
    layers[3].swap(0, 4);
    layers[6].pop();
    let stages = stages(layers);
    let run = Engine::new(1 << 20)
        .evaluate(&stages.targets.all(), &ACTIVE)
        .unwrap();
    let a = run.output(&stages.alignment).unwrap();
    assert_eq!(a.chains.len(), 3);
    assert_eq!(a.layers[3][2].chain, a.layers[0][0].chain);
    assert_eq!(a.layers[3][0].chain, a.layers[0][2].chain);
    assert_eq!(a.chains[a.layers[0][2].chain.unwrap()].layers, 0..6);
    let targets = &run.value[0];
    assert_eq!(targets.fingerprint(), run.value[2].fingerprint());
    assert_eq!(
        targets.as_slice(),
        &[
            [10000, 10000],
            [9600, 9600],
            [2000, 2000],
            [2000, 2000],
            [30000, 0]
        ]
    );
    let paths = WallPaths { loops };
    let projected =
        |t: &[Point]| WallStarts::from_targets(&paths, &Artifact::default(), t, 0).unwrap();
    let starts = projected(targets);
    assert_eq!(starts.loops[1].entry, [9600, 9600]);
    assert_eq!(starts.loops[2].entry, [2000, 2000]);
    assert!(matches!(starts.loops[3].entry, [1600, 2000] | [2000, 1600]));
    let mut direct = targets.to_vec();
    direct[1] = targets[0];
    assert_ne!(projected(&direct).loops[1].entry, starts.loops[1].entry);
}

#[test]
fn chain_diagnostics_do_not_dirty_layer_keys() {
    let engine = Engine::new(1 << 20);
    let square = vec![wall(rect(0, 0, 5000, 5000))];
    let short = stages(vec![square.clone(); 5]);
    let first = engine.evaluate(&short.targets.all(), &ACTIVE).unwrap();
    let long = stages(vec![square; 6]);
    let next = engine.evaluate(&long.targets.all(), &ACTIVE).unwrap();
    assert!(first.output(&short.alignment).unwrap().chains.is_empty());
    assert_eq!(next.output(&long.alignment).unwrap().chains.len(), 1);
    assert_eq!(next.stats(&long.alignment.node).computed, 1);
    assert_eq!(next.stats(&long.scores.node).computed, 1);
    assert_eq!(next.stats(&long.targets.node).computed, 0);
    assert_eq!(next.stats(&long.targets.node).unique_keys, 1);
    assert_eq!(first.value[0].fingerprint(), next.value[5].fingerprint());
    let back = engine.evaluate(&short.targets.all(), &ACTIVE).unwrap();
    assert_eq!(back.stats(&short.alignment.node).reused, 1);
    assert_eq!(back.value.fingerprint(), first.value.fingerprint());
}

#[test]
fn smoothed_midpoints_split_edges_and_preserve_the_tail_gap() {
    // Only the bottom midpoint is supported. A small jog in the middle
    // of the stack should smooth out instead of snapping to a corner.
    let tops: Vec<_> = (1..=8).map(|i| i * 200).collect();
    let paths: Vec<_> = (0..8)
        .map(|i| {
            let x = if i == 4 { 700 } else { 0 };
            WallPaths {
                loops: vec![wall(rect(x, 0, x + 10000, 5000))],
            }
        })
        .collect();
    let walls = stack(&tops, paths.clone());
    let regions = stack(&tops, vec![vec![rect(3000, -1000, 7000, 1000)]; 8]);
    let stages = build(
        &source(Mesh::new()),
        (&walls, None),
        &on_section_grid(&regions),
        Default::default(),
        0.,
        SETTINGS,
        widths(),
    );
    let run = Engine::new(1 << 20)
        .evaluate(&stages.targets.all(), &ACTIVE)
        .unwrap();
    let a = run.output(&stages.alignment).unwrap();
    assert_eq!(a.chains[0].layers, 1..8);
    assert_eq!(a.chains[0].segments, 1);
    // Symmetry yields the constant weighted mean 5.1 mm.
    for (i, path) in paths.iter().enumerate().skip(1) {
        let seam = a.layers[i][0];
        assert_eq!(seam.candidate, 1);
        close(seam.position_mm[0], 5.1);
        let starts =
            WallStarts::from_targets(path, &Artifact::default(), &run.value[i], 45).unwrap();
        assert_eq!(starts.loops[0].entry, [5100, 0]);
        assert_eq!(starts.loops[0].exit, [5055, 0]);
        assert_eq!(starts.loops[0].segments, 5);
    }
}

#[test]
fn no_candidates_preserves_a_valid_inset_and_empty_schedule() {
    let empty = stages(vec![]);
    let engine = Engine::new(1 << 20);
    assert!(
        engine
            .evaluate(&empty.targets.all(), &ACTIVE)
            .unwrap()
            .value
            .is_empty()
    );
    let mut inset = wall(rect(-50, 5, 50, 105));
    inset.depth = 1;
    let orphan = stages(vec![vec![inset]]);
    let run = engine.evaluate(&orphan.targets.all(), &ACTIVE).unwrap();
    assert!(run.output(&orphan.alignment).unwrap().layers[0].is_empty());
    assert_eq!(run.value[0].as_slice(), &[[-50, 5]]);
}

#[test]
fn upward_miss_skips_one_predecessor_while_reaching_the_top_does_not() {
    // At the recess, project onto the common corner of neighbouring
    // squares. Their ordinary winners are on opposite, distant corners.
    let mut paths = vec![vec![wall(rect(0, 0, 5000, 5000))]; 8];
    let mut upper = rect(5000, 5000, 10000, 10000);
    upper.rotate_left(2);
    paths[1] = vec![wall(upper)];
    paths[2] = vec![elbow([5000, 5000])];
    let run = |stack| {
        let s = stages(stack);
        Engine::new(1 << 20)
            .evaluate(&s.alignment, &ACTIVE)
            .unwrap()
            .value
    };
    let top = run(paths.clone());
    let id = top.layers[2][0].chain.unwrap();
    assert_eq!(top.chains[id].seed_layer, LayerId(2));
    assert_eq!(top.skipped_layer(id), None);
    assert_eq!(top.layers[1][0].chain, Some(id));

    paths.push(vec![wall(rect(30000, 30000, 32000, 32000))]);
    let miss = run(paths.clone());
    let id = miss.layers[2][0].chain.unwrap();
    assert_eq!(miss.chains[id].seed_layer, LayerId(2));
    assert_eq!(miss.skipped_layer(id), Some(LayerId(1)));
    assert_eq!(miss.layers[0][0].chain, Some(id));
    assert_eq!(miss.layers[1][0].chain, None);
    assert_eq!(miss.layers[1][0].position_mm[..2], [10., 10.]);
    assert!(miss.layers[2..8].iter().all(|l| l[0].chain == Some(id)));

    // A genuinely empty layer is never bridged by the direction change.
    paths[1].clear();
    let empty = run(paths);
    assert_eq!(empty.layers[0][0].chain, None);
    let id = empty.layers[2][0].chain.unwrap();
    assert_eq!(empty.skipped_layer(id), None);
}
