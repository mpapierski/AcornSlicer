use super::*;
use crate::{Ring, bead::Line};
fn build() -> Build {
    Build(Generate {
        line: Line {
            width_um: 420,
            pitch_um: 377,
        },
        nozzle_um: 400,
        fitted: true,
    })
}
fn rect(w: i64, h: i64) -> Ring {
    vec![[0, 0], [w, 0], [w, h], [0, h]]
}

fn fit(material: Regions) -> Vec<SolidPath> {
    let a = Artifact::new(material);
    let inputs = Some((a.clone(), a.clone()));
    let make = || build().run(&inputs).unwrap();
    let bands = make();
    assert_eq!(bands.raw, make().raw);
    assert_eq!(bands.offset_islands, 0);
    for p in &bands.raw.paths {
        assert!(p.points.len() > 1 && p.points.array_windows().all(|[a, b]| a != b));
        assert_eq!(p.from_loop, p.points.first() == p.points.last());
        assert_eq!(p.widths_um.len() + 1, p.points.len());
        assert_eq!(p.widths_um.len(), p.floating.len());
        assert!(p.widths_um.iter().all(|&w| w > 0));
        assert!(geometry::covers_path(&a, &p.points).unwrap());
    }
    bands.raw.paths
}

#[test]
fn the_wall_clip_can_split_a_taper_into_two_short_centre_strokes() {
    // At the waist the overlap contributes 60 µm of a 130 µm strip.
    // The part left after clipping is below the 100 µm beading threshold.
    let strip = vec![
        [-2600, -430],
        [-1200, -430],
        [-600, -155],
        [0, -70],
        [600, -70],
        [1200, -155],
        [1800, -430],
        [3200, -430],
        [3200, 60],
        [-2600, 60],
    ];
    let body = Artifact::new(vec![strip]);
    for (margin, count) in [(0, 2), (60, 1)] {
        let interior = Artifact::new(vec![vec![
            [-3000, -800],
            [3600, -800],
            [3600, margin],
            [-3000, margin],
        ]]);
        let bands = build()
            .run(&Some((body.clone(), interior.clone())))
            .unwrap();
        assert_eq!(bands.variable_islands, 1);
        assert_eq!(bands.raw.paths.len(), count);
        for p in &bands.raw.paths {
            assert!(!p.from_loop && geometry::covers_path(&interior, &p.points).unwrap());
            if count == 2 {
                assert!(p.points.iter().all(|v| v[0] < 0) || p.points.iter().all(|v| v[0] > 600));
            }
        }
    }
}

#[test]
fn parallel_edges_use_matched_pairs_and_one_odd_middle_line() {
    for (h, expected) in [
        (300, vec![(false, 383)]),
        (820, vec![(true, 453)]),
        (1170, vec![(true, 420), (false, 459)]),
        (1600, vec![(true, 420), (true, 466)]),
    ] {
        let paths = fit(vec![rect(10000, h)]);
        assert_eq!(paths.len(), expected.len(), "{h}: {paths:?}");
        for (i, (p, (closed, w))) in paths.iter().zip(expected).enumerate() {
            assert_eq!(p.from_loop, closed, "{h}: {p:?}");
            assert!(p.widths_um.iter().all(|&v| v == w), "{h}: {p:?}");
            assert_eq!((p.component, p.pass), (Some(0), i));
        }
    }
}

#[test]
fn the_last_rib_of_the_seed_site_protects_only_insets_that_reach_it() {
    // Exercise the supplied contour, without the closing and opening
    // offsets applied before building the Voronoi diagram.
    let starts = |ring| {
        let config = build().0;
        let strategy = spacing::Strategy::new(config.line, config.nozzle_um);
        let island = vec![ring];
        let mut graph = skeleton::Skeleton::build(&island, strategy).unwrap();
        graph.distribute(strategy);
        let paths = junctions::paths(&graph, &island, config.line.pitch_um)
            .unwrap()
            .unwrap();
        paths
            .iter()
            .map(|p| {
                let from = p.samples[0].p;
                let to = p.samples.last().unwrap().p;
                assert_eq!(from == to, !p.odd);
                (from, to)
            })
            .collect::<Vec<_>>()
    };

    // The right side is last in the Voronoi sweep. Its bottom quad
    // starts on a rib one half of the short dimension above the corner.
    for (w, h) in [(2400, 8000), (8000, 2400)] {
        let mut ring = rect(w, h);
        let base = starts(ring.clone());
        assert_eq!(base.len(), 3);
        assert!(base.iter().all(|([x, y], _)| *x > w / 2 && *y == 1200));
        ring.rotate_left(2);
        assert_eq!(starts(ring), base);
    }

    // The lower chamfer ends at y=800. The last rib now reaches
    // 977 µm into the material. The next two insets cannot reach it
    // and use the first contributing site of the remaining walk.
    let paths = starts(vec![
        [0, 0],
        [4000, 0],
        [4300, 800],
        [4300, 6800],
        [0, 6800],
    ]);
    assert_eq!(paths.len(), 6);
    assert!(paths[..3].iter().all(|([_, y], _)| *y == 977));
    for ([x, y], _) in &paths[3..5] {
        assert!(*y > 977 && (x + y - 4300).abs() <= 1);
    }
    // The open odd centre bead retains the preceding site's direction.
    assert_eq!(paths[5], ([2150, 4650], [2150, 2150]));
}

#[test]
fn an_open_middle_line_keeps_its_direction_when_the_contour_origin_changes() {
    let mut strip = rect(10000, 300);
    let base = fit(vec![strip.clone()]);
    assert_eq!(base.len(), 1);
    let path = &base[0];
    assert!(!path.from_loop);
    // The vertical right end is last in the Voronoi sweep. Its preceding
    // bottom edge owns the centre bead, traversed with that edge on the right.
    assert!(path.points[0][0] < path.points.last().unwrap()[0]);
    strip.rotate_left(2);
    assert_eq!(fit(vec![strip]), base);
}

#[test]
fn taper_is_one_reversible_track_with_locally_widened_ends() {
    let paths = fit(vec![vec![[0, 0], [10000, 0], [10000, 570], [0, 250]]]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0];
    assert!(!path.from_loop);
    assert!(path.widths_um.iter().all(|w| (383..=613).contains(w)));
    assert!(
        path.widths_um.iter().max().unwrap() - path.widths_um.iter().min().unwrap() > 100,
        "{path:?}"
    );
}

#[test]
fn pointed_strip_starts_its_middle_line_at_the_minimum_feature() {
    // At a 1:10 slope the width across the bisector first reaches 100 µm
    // just beyond x = 1 mm. The first transition rib is a few µm further in.
    // Use the contour as supplied to the diagram, after any closing.
    let params = build().0;
    let strategy = spacing::Strategy::new(params.line, params.nozzle_um);
    let island = vec![vec![[0, 0], [3000, 0], [3000, 300]]];
    let mut graph = skeleton::Skeleton::build(&island, strategy).unwrap();
    graph.distribute(strategy);
    let paths = junctions::paths(&graph, &island, params.line.pitch_um)
        .unwrap()
        .unwrap();
    assert_eq!(paths.len(), 1);
    let samples = &paths[0].samples;
    let [x, y] = samples.iter().map(|s| s.p).min().unwrap();
    assert!((1000..=1020).contains(&x));
    assert!((50..=51).contains(&y));
    assert!(samples.iter().any(|s| s.p[0] > 2800));
    assert!(samples.iter().all(|s| s.spacing == 340.));
    assert!(fit(vec![vec![[0, 0], [3000, 0], [3000, 90]]]).is_empty());
}

#[test]
fn tapered_strip_changes_from_one_to_two_without_a_duplicate_middle() {
    let paths = fit(vec![vec![[0, 0], [10000, 0], [10000, 860], [0, 480]]]);
    let crossings = |x: i64| {
        paths
            .iter()
            .flat_map(|p| p.segments())
            .filter(|([[a, _], [b, _]], _)| (*a < x) != (*b < x))
            .count()
    };
    assert_eq!(crossings(1000), 1, "{paths:?}");
    assert_eq!(crossings(9000), 2, "{paths:?}");
}

#[test]
fn holes_and_disconnected_material_constrain_every_link() {
    let mut hole = rect(8000, 4000);
    for p in &mut hole {
        p[0] += 1000;
        p[1] += 1000;
    }
    hole.reverse();
    let other = vec![[10100, 0], [10550, 0], [10550, 6000], [10100, 6000]];
    let paths = fit(vec![rect(10000, 6000), hole, other]);
    assert!(paths.iter().any(|p| p.from_loop));
    assert_ne!(
        paths.first().unwrap().component,
        paths.last().unwrap().component
    );
}

#[test]
fn isolated_maximum_and_subminimum_features() {
    let paths = fit(vec![rect(1170, 1170)]);
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert_eq!(paths[1].points.len(), 6);
    assert!(fit(vec![rect(10000, 90)]).is_empty());
    assert!(fit(vec![rect(150, 150)]).is_empty());
}

#[test]
fn straight_runs_and_reentrant_corners_keep_their_coverage() {
    let mut edge = vec![
        [0, 0],
        [5000, 0],
        [10000, 0],
        [10000, 400],
        [400, 400],
        [400, 5500],
        [400, 10000],
        [0, 10000],
    ];
    let paths = fit(vec![edge.clone()]);
    edge.remove(5);
    edge.remove(1);
    assert_eq!(paths, fit(vec![edge]));
    assert_eq!(paths.len(), 1);
    assert!(paths[0].points.iter().any(|p| p[0] > 9000));
    assert!(paths[0].points.iter().any(|p| p[1] > 9000));
}

#[test]
fn band_contact_includes_a_shared_edge_but_preserves_a_micron_of_clearance() {
    let square = |x, y, d| {
        rect(d, d)
            .into_iter()
            .map(|[a, b]| [x + a, y + b])
            .collect::<Ring>()
    };
    let mut hole = square(100, 100, 800);
    hole.reverse();
    let lower = geometry::BandContact::new(&[square(0, 0, 1000), hole]);
    assert!(lower.touches(&[square(1000, 100, 200)]).unwrap());
    assert!(!lower.touches(&[square(1001, 100, 200)]).unwrap());
    assert!(!lower.touches(&[square(101, 101, 300)]).unwrap());
    assert!(lower.touches(&[square(100, 101, 300)]).unwrap());
    assert!(!lower.touches(&[]).unwrap());
}

#[test]
fn floating_arms_start_at_the_first_visited_site_of_a_pinched_strip() {
    // The 80 µm waist leaves two open centre beads in one island.
    // The right end is last in the Voronoi sweep. Its adjacent bottom
    // edge reaches the right bead first, despite tracing the left arm first.
    let mut strip = vec![
        [0, 0],
        [4000, 0],
        [4500, 110],
        [7500, 110],
        [8000, 0],
        [12000, 0],
        [12000, 300],
        [8000, 300],
        [7500, 190],
        [4500, 190],
        [4000, 300],
        [0, 300],
    ];
    let runs = |ring| build().variable(&vec![ring], 7).unwrap().unwrap();
    let paths = runs(strip.clone());
    assert_eq!(paths.strokes.len(), 2);
    // Keep ordinary concentric storage and both original directions.
    assert!(paths.strokes[0].points.last().unwrap()[0] < 4500);
    assert!(paths.strokes[1].points[0][0] > 7500);
    for arm in &paths.strokes {
        assert!(arm.points[0][0] < arm.points.last().unwrap()[0]);
    }
    assert_eq!(paths.floating, [8, 7]);
    let mut flat = strip.clone();
    flat[2][1] = 0;
    flat[3][1] = 0;
    flat[8][1] = 80;
    flat[9][1] = 80;
    // Both arms now share the same first site. Preserve the stable order.
    assert_eq!(runs(flat).floating, [7, 8]);

    strip.rotate_left(5);
    let rotated = runs(strip);
    assert_eq!(rotated.strokes, paths.strokes);
    assert_eq!(rotated.floating, paths.floating);
}

#[test]
fn floating_order_only_blocks_adjacent_supported_insets() {
    let path = |depth, odd, x, start, end| junctions::Pass {
        depth,
        odd,
        arm_visit: None,
        samples: [start, end]
            .map(|y| bead::Sample {
                p: [x, y],
                spacing: 400.,
            })
            .to_vec(),
    };
    let lines = [
        path(0, false, -3000, 0, 500),
        path(0, false, 5000, 0, 500),
        path(1, true, -2600, 500, 0),
        path(1, true, 4600, 0, 500),
        // Far from the regular contours and one inset deeper than the
        // odd lines. Neither odd line may impose an ordering constraint.
        path(2, true, 4200, 500, 0),
    ];
    assert_eq!(ordering::floating(&lines), [0, 2, 4, 1, 3]);
    // The second stroke is nearest, but depends on the third.
    let lines = [
        path(0, false, 0, 0, 500),
        path(0, false, 1800, 0, 500),
        path(1, false, 1400, 0, 500),
    ];
    assert_eq!(ordering::floating(&lines), [0, 1, 2]);
}

#[test]
fn taper_subdivision_cannot_consume_the_preceding_constant_bead() {
    let samples = [300., 300., 390.]
        .into_iter()
        .enumerate()
        .map(|(i, spacing)| bead::Sample {
            p: [i as i64 * 1000, 0],
            spacing,
        })
        .collect::<Vec<_>>();
    let (points, widths) = bead::variable(&samples, 43).unwrap();
    assert_eq!(points, [[0, 0], [1000, 0], [1500, 0], [2000, 0]]);
    assert_eq!(widths, [343, 366, 411]);
}

#[test]
fn shallow_waists_and_bulges_merge_only_within_the_width_and_distance_limits() {
    for (outer, middle, span, expected) in [
        (660, 580, 6000, [2, 2, 2]),
        (580, 660, 6000, [1, 1, 1]),
        (660, 380, 6000, [2, 1, 2]),
        (580, 800, 6000, [1, 2, 1]),
        (660, 580, 105000, [2, 1, 2]),
    ] {
        let w = span + 10000;
        let ring = vec![
            [0, 0],
            [w, 0],
            [w, outer],
            [w - 3000, outer],
            [w - 5000, middle],
            [5000, middle],
            [3000, outer],
            [0, outer],
        ];
        let paths = fit(vec![ring]);
        let cuts = [1000, w / 2, w - 1000].map(|x| {
            paths
                .iter()
                .flat_map(|p| p.segments())
                .filter(|([[a, _], [b, _]], _)| (*a < x) != (*b < x))
                .count()
        });
        assert_eq!(
            cuts, expected,
            "outer {outer}, middle {middle}, span {span}"
        );
    }
}
