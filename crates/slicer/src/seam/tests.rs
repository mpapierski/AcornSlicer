use super::*;
use crate::{
    LayerId, LayerSchedule, LayerStack, Planning, Ring, Seam, Slicer, Strength, Wall, WallResolution,
};
use mesh::{Mesh, Plate, SliceSettings};
use pipeline::{Action, Artifact, Engine, Stage};
use std::hash::Hash;
use std::sync::{Arc, atomic::AtomicBool};

const SETTINGS: AlignedSettings = AlignedSettings {
    nozzle_um: 400,
    away_from_overhangs: true,
};
static ACTIVE: AtomicBool = AtomicBool::new(false);

#[test]
#[ignore = "set SEAM_BENCHY_STL to a local 3DBenchy STL"]
fn benchy_cold_and_warm() {
    let path = std::env::var("SEAM_BENCHY_STL").unwrap();
    let mesh = mesh::parse_stl(&std::fs::read(path).unwrap()).unwrap();
    let mut plate = Plate::default();
    let id = plate.add("Benchy", mesh).unwrap();
    let object = plate.get(id).unwrap();
    let slicer = Slicer::default();
    let plan = slicer.plan_with(
        &plate,
        SliceSettings::default(),
        Strength::default(),
        &Default::default(),
        Planning {
            wall_resolution: WallResolution { max_deviation_um: 12 },
            seam: Seam::Aligned,
            seam_placement_away_from_overhangs: true,
            ..Planning::default()
        },
    );
    let branch = &plan.branches[0];
    let stages = branch.seams.as_ref().unwrap();
    let all = branch.wall_starts.all();
    let start = std::time::Instant::now();
    let cold = slicer.engine.evaluate(&all, &ACTIVE).unwrap();
    let elapsed = start.elapsed();
    let visibility = cold.event(&stages.visibility.node, None).unwrap();
    let field = cold.output(&stages.visibility).unwrap();
    let alignment = cold.output(&stages.alignment).unwrap();
    assert!(!alignment.chains.is_empty());
    assert_eq!(cold.value.len(), alignment.layers.len());
    assert_eq!(field.samples().len(), 30_000);
    let mut points = 0;
    let mut winners = 0;
    let mut bytes = visibility::SampleMesh::bytes(field) + align::Align::bytes(alignment);
    let mut occluded = false;
    let mut overhanging = false;
    for (i, starts) in cold.value.iter().enumerate() {
        let layer = cold.layer_output(&stages.scores, LayerId(i)).unwrap();
        let targets = cold.layer_output(&stages.targets, LayerId(i)).unwrap();
        assert_eq!(targets.len(), starts.loops.len());
        assert_eq!(alignment.layers[i].len(), layer.winners.len());
        for (seam, perimeter) in alignment.layers[i].iter().zip(&layer.candidates.perimeters) {
            assert!(perimeter.range.contains(&seam.candidate));
            assert!(seam.position_mm.into_iter().all(f32::is_finite));
            if let Some(id) = seam.chain {
                assert!(alignment.chains[id].layers.contains(&i));
            }
        }
        occluded |= layer.points.iter().any(|s| s.visibility < 0.5);
        overhanging |= layer.points.iter().any(|s| s.overhang_mm > 0.);
        assert_eq!(layer.points.len(), layer.candidates.points.len());
        assert_eq!(layer.winners.len(), layer.candidates.perimeters.len());
        for (p, winner) in layer.candidates.perimeters.iter().zip(&layer.winners) {
            assert!(p.range.contains(winner));
            assert!(
                layer.points[p.range.clone()]
                    .iter()
                    .all(|s| !s.compare(&layer.points[*winner]).is_lt())
            );
        }
        assert!(
            layer
                .points
                .iter()
                .all(|s| (0.0..=1.0).contains(&s.visibility) && s.penalty.is_finite())
        );
        points += layer.points.len();
        winners += layer.winners.len();
        bytes += score::Evaluate::bytes(layer) + place::Place::bytes(targets);
    }
    assert!(occluded && overhanging);
    let start = std::time::Instant::now();
    let warm = slicer.engine.evaluate(&all, &ACTIVE).unwrap();
    eprintln!(
        "{} triangles, {} layers, {points} points, {winners} winners, {} chains, {bytes} bytes, \
        cold {elapsed:?}, visibility {:?}, alignment {:?}, warm {:?}, fingerprint {}",
        object.triangle_count(),
        cold.value.len(),
        alignment.chains.len(),
        visibility.elapsed,
        cold.event(&stages.alignment.node, None).unwrap().elapsed,
        start.elapsed(),
        cold.value.fingerprint().short()
    );
    assert_eq!(cold.value.fingerprint(), warm.value.fingerprint());
    assert_eq!(warm.stats(&stages.scores.node).computed, 0);
    assert_eq!(warm.stats(&stages.visibility.node).reused, 1);
    assert_eq!(warm.stats(&stages.alignment.node).reused, 1);
    assert_eq!(warm.stats(&stages.targets.node).computed, 0);
    assert_eq!(warm.stats(&branch.wall_starts.node).computed, 0);
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Ring {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn widths() -> crate::LineWidths {
    crate::LineWidths {
        outer_um: 400,
        ..Default::default()
    }
}

fn wall(points: Ring) -> Wall {
    Wall {
        width_um: 400,
        depth: 0,
        points,
    }
}

fn stack<T: Hash + Send + Sync + 'static>(tops: &[u64], values: Vec<T>) -> LayerPort<T> {
    let schedule = LayerSchedule::new(tops.to_vec()).unwrap();
    let layers = values.into_iter().map(Artifact::new).collect();
    Port::source("Stack", Artifact::new(LayerStack::new(schedule, layers).unwrap())).layers()
}

fn source(mesh: Mesh) -> Port<Source> {
    Port::source("Mesh", Artifact::new(Source::new(Arc::new(mesh))))
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} vs {b}");
}

#[test]
fn external_loops_include_holes_ccw_and_midpoints_but_skip_insets() {
    let mut hole = rect(2000, 2000, 4000, 4000);
    hole.reverse();
    let mut inner = wall(rect(600, 600, 9400, 9400));
    inner.depth = 1;
    let paths = WallPaths {
        loops: vec![wall(rect(200, 200, 9801, 9800)), inner, wall(hole)],
    };
    let generate = candidates::Generate {
        nozzle_um: 400,
        outer_um: 400,
    };
    let c = generate.generate(&paths, &Default::default()).unwrap();
    assert_eq!(c.perimeters.len(), 2);
    assert_eq!(c.perimeters[0].range, 0..8);
    assert_eq!(c.perimeters[1].range, 8..16);
    assert!(c.perimeters[1].hole);
    assert_eq!(c.perimeters[1].wall, 2);
    assert_eq!(c.points[1].xy_mm, [(0.2 + 9.801) * 0.5, 0.2]);
    assert_eq!(c.points[8].xy_mm, [2., 2.]);
    for (i, p) in c.points.iter().enumerate() {
        assert_eq!(p.perimeter, i / 8);
        assert_eq!(p.midpoint, i % 2 == 1);
        close(
            p.angle_rad,
            if p.midpoint {
                0.
            } else {
                std::f32::consts::FRAC_PI_2
            },
        );
    }
    let empty = generate
        .generate(&WallPaths { loops: vec![] }, &Default::default())
        .unwrap();
    assert!(empty.perimeters.is_empty() && empty.points.is_empty());
}

#[test]
fn midpoint_threshold_uses_the_unscaled_float_endpoints() {
    // At 0.42 mm width the cutoff is 0.7056 mm. Rounding just the
    // integer delta would place both edges on the long side.
    let first_midpoint = |x: i64| {
        let paths = WallPaths {
            loops: vec![wall(vec![[x, x], [x + 116, x + 696], [x - 2000, x + 2000]])],
        };
        candidates::Generate {
            nozzle_um: 400,
            outer_um: 420,
        }
        .generate(&paths, &Default::default())
        .unwrap()
        .points[1]
            .midpoint
    };
    assert!(!first_midpoint(-30000));
    assert!(first_midpoint(0));
}

#[test]
fn turns_reach_across_short_edges_and_prefer_recesses() {
    let paths = WallPaths {
        loops: vec![wall(vec![
            [0, 0],
            [2000, 0],
            [2000, 1000],
            [1000, 1000],
            [1000, 1100],
            [1000, 2000],
            [0, 2000],
        ])],
    };
    let c = candidates::Generate {
        nozzle_um: 400,
        outer_um: 400,
    }
    .generate(&paths, &Default::default())
    .unwrap();
    let at = |xy| c.points.iter().find(|p| p.xy_mm == xy).unwrap();
    let (corner, near, inside) = (at([0., 0.]), at([1., 1.1]), at([1., 1.]));
    close(inside.angle_rad, -std::f32::consts::FRAC_PI_2);
    assert!(near.angle_rad < -1.4 && near.angle_rad > inside.angle_rad);
    assert!(inside.angle_penalty() < corner.angle_penalty());
    assert!(corner.angle_penalty() < at([1., 0.]).angle_penalty());
    let tiny = candidates::Generate {
        nozzle_um: 400,
        outer_um: 400,
    }
    .generate(
        &WallPaths {
            loops: vec![wall(rect(0, 0, 10, 10))],
        },
        &Default::default(),
    )
    .unwrap();
    assert_eq!(tiny.points.len(), 4);
    assert!(tiny.points.iter().all(|p| p.angle_rad.is_finite()));
}

#[test]
fn aligned_comparison_has_distinct_winner_and_replacement_rules() {
    let score = |overhang_mm, penalty| Score {
        overhang_mm,
        penalty,
        ..Score::default()
    };
    let safe = score(0., 1.);
    assert!(safe.compare(&score(0.01, 0.)).is_lt());
    assert!(score(0.1, 0.).compare(&score(0.1, 2.)).is_eq());
    assert!(score(0., 0.8).compare(&safe).is_lt());
    assert!(score(0.03, 1.29).not_much_worse(&safe, 0.4));
    assert!(!score(0.03, 1.29).not_much_worse(&safe, 0.2));
    assert!(safe.not_much_worse(&score(0.05, 0.), 0.4));
    assert!(!score(0., 0.3).not_much_worse(&score(0., 0.), 0.4));
}

#[test]
fn actual_height_previous_material_holes_and_empty_layers() {
    let tops = [300, 460, 700, 900];
    let full = vec![rect(0, 0, 10000, 10000)];
    let mut hole = rect(4000, 100, 6000, 1000);
    hole.reverse();
    let regions = stack(
        &tops,
        vec![vec![rect(500, 0, 9500, 10000), hole], full.clone(), vec![], full],
    );
    let path = WallPaths {
        loops: vec![wall(rect(200, 200, 9800, 9800))],
    };
    let walls = stack(
        &tops,
        vec![path.clone(), path.clone(), WallPaths { loops: vec![] }, path],
    );
    let stages = build(
        &source(Mesh::cuboid([0.; 3], [10.; 3])),
        (&walls, None),
        &on_section_grid(&regions),
        Default::default(),
        0.,
        SETTINGS,
        widths(),
    );
    let all = Engine::new(1 << 22)
        .evaluate(&stages.scores.all(), &ACTIVE)
        .unwrap()
        .value;
    assert!(
        all[0]
            .points
            .iter()
            .all(|s| s.overhang_degree == 0. && s.extra_overhang == 0.)
    );
    assert_eq!(all[0].winners, [0]);
    let second = &all[1];
    close(second.height_mm(), 0.16);
    assert_eq!(second.position_mm(1), [5., 0.2, 0.38]);
    let through_hole = second.points[1];
    close(through_hole.outline_distance_mm, -0.2);
    close(through_hole.overhang_mm, 0.1 + 0.24 - 0.16);
    close(through_hole.overhang_degree, 0.34 / 0.4);
    close(through_hole.extra_overhang, through_hole.overhang_degree);
    close(second.points[7].overhang_mm, 0.3 + 0.24 - 0.16);
    assert_eq!(second.winners, [5]);
    assert!(!second.not_much_worse(1, 5));
    assert!(all[2].points.is_empty() && all[2].winners.is_empty());
    assert!(
        all[3]
            .points
            .iter()
            .all(|s| s.overhang_mm > 0. && s.penalty.is_finite())
    );
}

#[test]
fn occlusion_uses_source_z_and_is_repeatable_across_cold_engines() {
    // Two opposing faces separated by 1 mm. The right edge of the
    // left wall is hidden in the slot, the left edge fully exposed.
    let mut mesh = Mesh::cuboid([0., 0., 100.], [1., 10., 110.]);
    let other = Mesh::cuboid([2., 0., 100.], [3., 10., 110.]);
    mesh.positions.extend(other.positions);
    mesh.normals.extend(other.normals);
    let source = source(mesh);
    let walls = stack(
        &[10000],
        vec![WallPaths {
            loops: vec![wall(rect(200, 200, 800, 9800))],
        }],
    );
    let regions = stack(
        &[10000],
        vec![vec![rect(0, 0, 1000, 10000), rect(2000, 0, 3000, 10000)]],
    );
    let stages = build(
        &source,
        (&walls, None),
        &on_section_grid(&regions),
        Default::default(),
        -100.,
        SETTINGS,
        widths(),
    );
    let engine = Engine::new(1 << 22);
    let first = stages.scores.at(LayerId(0));
    let a = engine.evaluate(&first, &ACTIVE).unwrap();
    let b = Engine::new(1 << 22).evaluate(&first, &ACTIVE).unwrap();
    assert_eq!(a.value.fingerprint(), b.value.fingerprint());
    let field = a.output(&stages.visibility).unwrap();
    assert_eq!(
        field.fingerprint(),
        b.output(&stages.visibility).unwrap().fingerprint()
    );
    assert_eq!(field.samples().len(), 30_000);
    assert!(visibility::SampleMesh::bytes(field) < 1 << 20);
    close(field.at([0.2, 5., 105.]), 1.);
    assert!(field.at([0.8, 5., 105.]) < 0.3);
    close(field.at([0.8, 5., 5.]), 1.);
    let i = a.value.winners[0];
    assert_eq!(a.value.position_mm(i), [0.8, 5., 5.]);
    close(a.value.points[i].visibility, field.at([0.8, 5., 105.]));
    let moved = build(
        &source,
        (&walls, None),
        &on_section_grid(&regions),
        Default::default(),
        0.,
        SETTINGS,
        widths(),
    );
    let run = engine
        .evaluate(&moved.scores.at(LayerId(0)), &ACTIVE)
        .unwrap();
    assert_eq!(run.stats(&moved.visibility.node).reused, 1);
    assert_eq!(run.stats(&moved.candidates.node).reused, 1);
    assert_eq!(run.stats(&moved.scores.node).computed, 1);
    close(run.value.points[i].visibility, 1.);
}

#[test]
fn narrow_loop_uses_regional_flow_for_candidates_support_and_cache_keys() {
    let tops = [200, 400, 600];
    let mut narrow = wall(rect(40, 40, 640, 640));
    narrow.width_um = 379;
    let walls = stack(
        &tops,
        vec![
            WallPaths {
                loops: vec![narrow]
            };
            3
        ],
    );
    let regions = stack(&tops, vec![vec![rect(0, 0, 680, 680)]; 3]);
    let mesh = source(Mesh::new());
    let engine = Engine::new(1 << 20);
    let evaluate = |outer_um, first_um| {
        let widths = crate::LineWidths {
            outer_um,
            first_um: Some(first_um),
            ..widths()
        };
        let stages = build(
            &mesh,
            (&walls, None),
            &on_section_grid(&regions),
            Default::default(),
            0.,
            SETTINGS,
            widths,
        );
        let run = engine.evaluate(&stages.scores.all(), &ACTIVE).unwrap();
        (stages, run)
    };
    // At 420 µm, a 0.6 mm edge does not exceed four times width².
    // Its overhang is 0.6 × 0.42 − 0.04 − 0.2 mm.
    let (_, original) = evaluate(420, 500);
    assert_eq!(original.value[0].candidates.perimeters[0].width_um, 500);
    assert_eq!(original.value[1].candidates.perimeters[0].width_um, 420);
    assert_eq!(original.value[1].points.len(), 4);
    close(original.value[1].points[0].overhang_mm, 0.012);

    let (stages, edit) = evaluate(379, 500);
    assert_eq!(edit.value[1].points.len(), 8);
    close(edit.value[1].points[0].overhang_mm, 0.);
    assert_eq!(edit.stats(&stages.visibility.node).reused, 1);
    assert_eq!(edit.stats(&stages.candidates.node).computed, 1);
    assert_eq!(edit.stats(&stages.scores.node).computed, 2);
    let (stages, first) = evaluate(379, 450);
    assert_eq!(first.stats(&stages.scores.node).computed, 1);
    assert_eq!(first.value[0].candidates.perimeters[0].width_um, 450);
    let (stages, undo) = evaluate(420, 500);
    assert_eq!(undo.stats(&stages.candidates.node).computed, 0);
    assert_eq!(undo.stats(&stages.scores.node).computed, 0);
    assert_eq!(undo.value.fingerprint(), original.value.fingerprint());
}

#[test]
fn fractional_support_changes_only_the_openings_above_it_and_undo_hits_cache() {
    use crate::{
        WallTransitions, geometry::FinePolygons, overhang::SeamContours, resolution::WallSamples,
    };
    let engine = Engine::new(1 << 20);
    let source = source(Mesh::new());
    let tops = [200, 400, 600, 800];
    let path = WallPaths {
        loops: vec![wall(rect(0, -500, 3000, 500))],
    };
    let walls = stack(&tops, vec![path; 4]);
    let samples = walls.derive("Wall samples", |p| WallSamples {
        paths: Artifact::new(p.clone()),
        detail: Artifact::default(),
        origin: [0; 2],
    });
    let changes = walls.context("Support changes", |_, _| WallTransitions::default());
    let arcs = walls.context("Arc ends", |_, _| vec![vec![]]);
    let evaluate = |shift| {
        let sections = stack(
            &tops,
            (0..4)
                .map(|i| {
                    let offset = if i == 1 { shift } else { 0 };
                    FinePolygons::new(&[rect(-1000, -1000, 4000, 0)])
                        .project(|[x, y]| [x, y + offset])
                        .grid()
                })
                .collect(),
        );
        let lower = sections.window(-1..=-1, Boundary::Empty).unwrap();
        let contours = samples
            .zip(&changes)
            .zip(&arcs.zip(&lower))
            .map(SeamContours {
                resolution: WallResolution {
                    max_deviation_um: 12,
                },
                nozzle_um: 400,
            });
        let paths = contours.select("Openings", |c| &c.paths);
        let stages = build(
            &source,
            (&paths, Some(&contours)),
            &sections,
            Default::default(),
            0.,
            SETTINGS,
            widths(),
        );
        let run = engine.evaluate(&stages.candidates.all(), &ACTIVE).unwrap();
        let openings = run.layer_output(&contours, LayerId(2)).unwrap();
        let candidates = &run.value.at(LayerId(2)).unwrap().points;
        let y = candidates
            .iter()
            .find(|p| !p.midpoint && p.xy_mm[1] > 0.1 && p.xy_mm[1] < 0.3)
            .unwrap()
            .xy_mm[1];
        (
            openings.paths.fingerprint(),
            run.value.fingerprint(),
            y,
            run.stats(&contours.node).computed,
            run.stats(&stages.candidates.node).computed,
        )
    };
    let a = evaluate(0);
    let b = evaluate(40);
    assert_eq!(a.0, b.0);
    assert_ne!(a.1, b.1);
    close(a.2, 0.2);
    close(b.2, 0.2004);
    assert_eq!((b.3, b.4), (1, 1));
    let undo = evaluate(0);
    assert_eq!(a.1, undo.1);
    assert_eq!((undo.3, undo.4), (0, 0));
}

#[test]
fn stage_keys_follow_effective_settings_and_only_two_outlines() {
    let source = source(Mesh::cuboid([0.; 3], [10.; 3]));
    let engine = Engine::new(1 << 23);
    let path = WallPaths {
        loops: vec![wall(rect(200, 200, 9800, 9800))],
    };
    let build_with = |tops: &[u64], delta, settings| {
        let walls = stack(tops, vec![path.clone(); 4]);
        let mut areas = vec![vec![rect(0, 0, 10000, 10000)]; 4];
        areas[1][0][0][0] += delta;
        build(
            &source,
            (&walls, None),
            &on_section_grid(&stack(tops, areas)),
            Default::default(),
            0.,
            settings,
            widths(),
        )
    };
    let tops = [200, 400, 600, 800];
    let stages = build_with(&tops, 0, SETTINGS);
    let candidates = engine
        .evaluate(&stages.candidates.at(LayerId(2)), &ACTIVE)
        .unwrap();
    assert!(candidates.output(&stages.visibility).is_none());
    let single = engine.evaluate(&stages.scores.at(LayerId(2)), &ACTIVE).unwrap();
    assert_eq!(single.stats(&stages.visibility.node).computed, 1);
    assert_eq!(single.stats(&stages.candidates.node).reused, 1);
    assert_eq!(single.stats(&stages.scores.node).logical, 1);
    let all = engine.evaluate(&stages.scores.all(), &ACTIVE).unwrap();
    assert_eq!(all.stats(&stages.candidates.node).unique_keys, 1);
    assert_eq!(all.stats(&stages.scores.node).unique_keys, 4);
    let edited = build_with(&tops, 50, SETTINGS);
    let run = engine.evaluate(&edited.scores.all(), &ACTIVE).unwrap();
    assert_eq!(run.stats(&edited.candidates.node).computed, 0);
    assert_eq!(run.stats(&edited.visibility.node).reused, 1);
    for i in 0..4 {
        assert_eq!(
            run.event(&edited.scores.node, Some(LayerId(i))).unwrap().action == Action::Computed,
            (1..=2).contains(&i)
        );
    }
    let no_extension = build_with(
        &tops,
        0,
        AlignedSettings {
            away_from_overhangs: false,
            ..SETTINGS
        },
    );
    let run = engine.evaluate(&no_extension.scores.all(), &ACTIVE).unwrap();
    assert_eq!(run.stats(&no_extension.scores.node).computed, 3);
    assert_eq!(run.stats(&no_extension.visibility.node).reused, 1);
    assert_eq!(run.stats(&no_extension.candidates.node).computed, 0);
    assert!(
        run.value
            .iter()
            .flat_map(|s| &s.points)
            .all(|p| p.extra_overhang == 0.)
    );
    let nozzle = build_with(
        &tops,
        0,
        AlignedSettings {
            nozzle_um: 500,
            ..SETTINGS
        },
    );
    let run = engine.evaluate(&nozzle.scores.all(), &ACTIVE).unwrap();
    assert_eq!(run.stats(&nozzle.visibility.node).reused, 1);
    assert_eq!(run.stats(&nozzle.candidates.node).computed, 1);
    // Square angles are identical at 0.4 and 0.5 mm. Rejoin cached scores.
    assert_eq!(run.stats(&nozzle.scores.node).computed, 0);
    let taller = build_with(&[200, 400, 600, 900], 0, SETTINGS);
    let run = engine.evaluate(&taller.scores.all(), &ACTIVE).unwrap();
    assert_eq!(run.stats(&taller.scores.node).computed, 1);
    assert_eq!(run.stats(&taller.candidates.node).computed, 0);
    assert_eq!(run.stats(&taller.visibility.node).reused, 1);
}

mod alignment;
