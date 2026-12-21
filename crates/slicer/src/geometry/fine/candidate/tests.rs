// SPDX-License-Identifier: AGPL-3.0-only
use super::super::FinePolygons;
use super::{Edge, clear};
use crate::geometry::{Ring, canonical, paths};

// The extra scan level comes from a hole on the other side of the solid.
// These are working-grid coordinates for the pinned 6.2.9 intersection.
fn slotted(width: i64, height: i64, level: i64) -> Vec<Ring> {
    vec![
        vec![[-1300000, 0], [0, 0], [width, height], [-1300000, height]],
        vec![
            [-1000000, 100000],
            [-1000000, level],
            [-750000, level],
            [-750000, 100000],
        ],
    ]
}

fn intersect(a: &[Ring], b: &[Ring]) -> Vec<Ring> {
    FinePolygons(paths(a))
        .candidate_intersection(&FinePolygons(paths(b)))
        .unwrap()
        .into_working_rings()
}

#[test]
fn shared_top_and_real_kink_require_different_answers() {
    let a = slotted(350000, 1799999, 550000);
    let b = slotted(350000, 1800000, 550000);
    let mut corner = a.clone();
    corner[0].insert(2, [106944, 550000]);
    let raw = |r: &[Ring]| {
        FinePolygons(paths(r))
            .intersection(&FinePolygons(paths(&b)))
            .unwrap()
            .into_working_rings()
    };
    assert_eq!(raw(&a), raw(&corner));
    for (first, second) in [(&a, &b), (&b, &a)] {
        assert_eq!(intersect(first, second), canonical(paths(&a)));
    }
    assert_eq!(intersect(&corner, &b), canonical(paths(&corner)));
    assert_eq!(intersect(&b, &corner), canonical(paths(&corner)));
}

#[test]
fn horizontal_half_ticks_round_signed_offsets_even_after_a_clamped_split() {
    for h in [550000, 550001] {
        for sign in [-1, 1] {
            let transform = |mut rings: Vec<Ring>| {
                for ring in &mut rings {
                    for p in ring.iter_mut() {
                        p[0] = 199993 + sign * p[0];
                    }
                    if sign < 0 {
                        ring.reverse();
                    }
                }
                rings
            };
            let a = slotted(900000, 1799999, h);
            let b = slotted(900000, 1800000, h);
            let mut answer = a.clone();
            answer[0][2][0] -= 1;
            let (a, b) = (transform(a), transform(b));
            let expected = canonical(paths(&transform(answer)));
            assert_eq!(intersect(&a, &b), expected);
            assert_eq!(intersect(&b, &a), expected);
        }
    }
}

#[test]
fn preserve_interior_crossings_and_refuse_uncertain_intersections() {
    let a = slotted(350000, 1800000, 550000);
    let mut b = a.clone();
    b[0][1][0] += 1;
    b[0][2][0] -= 1;
    let out = intersect(&a, &b);
    assert!(out[0].contains(&[175000, 900000]));
    // Roundoff in the intercept calculation would displace the common
    // top. A nearly parallel pair alone is insufficient to remove a point.
    let top = [10452697, 679701];
    let near = Edge::new(top, [85258325, 10679698]);
    let far = Edge::new(top, [85258347, 10679701]);
    assert!(!far.meets_at_top(near));
}

#[test]
fn another_edge_cannot_enter_the_swept_triangle() {
    let patch = [[0, 0], [10, 9], [20, 20]];
    assert!(!clear(patch, [[10, 0], [10, 20]]));
    assert!(!clear(patch, [[2, 2], [0, 10]]));
    assert!(!clear(patch, [[10, 8], [10, 11]]));
    assert!(!clear(patch, [[5, 9], [15, 9]]));
    assert!(clear(patch, [[0, 0], [-5, 0]]));
    assert!(clear(patch, [[1, -1], [6, 2]]));
}
