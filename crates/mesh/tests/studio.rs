// SPDX-License-Identifier: AGPL-3.0-only
//! Golden results of Bambu Studio v02.09.02.62, compiled from its unmodified
//! sources (`oracle/build.sh`) with the macOS SDK 26.5 and clang for arm64 on
//! 2026-12-21. To see where a file differs, run `oracle/compare.sh` on it.
mod cases;

use cases::{Random, dump};
use mesh::studio::{Ring, cut_lines, make_loops, sort_by};
use mesh::{MeshHeight, ObjectFrame, PlaneSide, slice_mesh_in_frame};

#[test]
fn import_and_slicing_equal_studio() {
    let named = cases::cases()
        .into_iter()
        .map(|(name, stl)| (name.to_owned(), stl));
    let random = (0..100).map(|seed| (format!("random {seed}"), cases::random(seed)));
    let mut files: Vec<_> = named.chain(random).collect();
    files.sort();
    let golden = include_str!("golden/import.txt").lines().skip(1);
    let golden: Vec<_> = golden.map(|line| line.split_once(' ').unwrap()).collect();
    assert_eq!(files.len(), golden.len());
    for (digest, name) in golden {
        let (_, stl) = &files[files.binary_search_by_key(&name, |(n, _)| n).unwrap()];
        let ours = dump::digest(&dump::dump(stl, &dump::planes(stl)));
        assert_eq!(format!("{ours:016x}"), digest, "{name}");
    }
}

type Golden = (
    &'static str,
    &'static [&'static [[i64; 2]]],
    &'static [&'static [[i64; 2]]],
);

/// Loops and open chains 3 mm above the bed, as `oracle/main.cpp` wrote them.
#[test]
fn loops_keep_studios_order_starts_and_directions() {
    let golden: [Golden; 5] = [
        (
            "cube",
            &[&[
                [-499999, 500001],
                [-499999, -199999],
                [-499999, -499999],
                [-199999, -499999],
                [500001, -499999],
                [500001, -199999],
                [500001, 500001],
                [-199999, 500001],
            ]],
            &[],
        ),
        (
            "four facets on one edge",
            &[
                &[
                    [-999999, 1],
                    [-999999, -699999],
                    [-999999, -999999],
                    [-699999, -999999],
                    [1, -999999],
                    [1, -699999],
                    [1, 1],
                    [-699999, 1],
                ],
                &[
                    [1, 1000001],
                    [1, 300001],
                    [1, 1],
                    [300001, 1],
                    [1000001, 1],
                    [1000001, 300001],
                    [1000001, 1000001],
                    [300001, 1000001],
                ],
            ],
            &[],
        ),
        (
            "t junctions",
            &[&[
                [-499999, 500001],
                [-499999, -199999],
                [-499999, -499999],
                [-199999, -349999],
                [500001, 1],
                [500001, 1],
                [500001, -199999],
                [500001, 1],
                [500001, 300001],
                [100001, 100001],
                [100001, 500001],
                [-199999, 500001],
            ]],
            &[],
        ),
        (
            "narrow slit",
            &[&[
                [-199999, 500001],
                [-499999, 500001],
                [-499999, 300001],
                [-499999, 1],
                [-499999, -199999],
                [-499999, -499999],
                [-199999, -499999],
                [1, -499999],
                [300001, -499999],
                [500001, -499999],
                [500001, -13999],
                [500001, 310001],
                [500001, 500001],
                [300001, 500001],
                [1, 500001],
            ]],
            &[],
        ),
        (
            "wide slit",
            &[],
            &[&[
                [500001, 500001],
                [300001, 500001],
                [1, 500001],
                [-199999, 500001],
                [-499999, 500001],
                [-499999, 300001],
                [-499999, 1],
                [-499999, -199999],
                [-499999, -499999],
                [-199999, -499999],
                [1, -499999],
                [300001, -499999],
                [500001, -499999],
                [500001, -25999],
                [500001, 290001],
            ]],
        ),
    ];
    let cases: std::collections::HashMap<_, _> = cases::cases().into_iter().collect();
    for (name, loops, open) in golden {
        let mesh = mesh::parse_stl(&cases[name]).unwrap();
        let shift = ObjectFrame::new(mesh.bounds().unwrap()).shift();
        let cut = slice_mesh_in_frame(&mesh, 0., &[3.], PlaneSide::Below, MeshHeight::Centered);
        let local = |ring: &Ring| {
            ring.iter()
                .map(|p| [p[0] - shift[0], p[1] - shift[1]])
                .collect::<Ring>()
        };
        assert_eq!(
            cut.rings[0].iter().map(local).collect::<Vec<_>>(),
            loops,
            "{name}"
        );
        let layer = &cut.sections.layers[0];
        assert_eq!(
            layer.iter().filter(|p| !p.closed).count(),
            open.len(),
            "{name}"
        );

        let edges = mesh.surface().face_edge_ids();
        let vertices = ObjectFrame::new(mesh.bounds().unwrap()).transform(&mesh.surface(), 0.);
        let lines = cut_lines(
            &mesh.surface(),
            &vertices,
            &edges,
            &[3.],
            PlaneSide::Below,
            |_| {},
            || false,
        )
        .unwrap();
        assert_eq!(make_loops(&lines[0]).open, open, "{name}");
    }
}

fn order(keys: &[i32]) -> String {
    let mut by: Vec<i32> = (0..).take(keys.len()).collect();
    sort_by(&mut by, |&a, &b| keys[a as usize] < keys[b as usize]);
    let bytes: Vec<u8> = by.into_iter().flat_map(i32::to_le_bytes).collect();
    format!("{:016x}", dump::digest(&bytes))
}

#[test]
fn ties_leave_the_sort_like_libcxx() {
    for line in include_str!("golden/sort.txt").lines().skip(1) {
        let (digest, input) = line.split_once(' ').unwrap();
        let (killer, input) = input
            .strip_prefix("killer ")
            .map_or((false, input), |keys| (true, keys));
        let numbers: Vec<i32> = input.split(' ').map(|v| v.parse().unwrap()).collect();
        let keys = if killer {
            numbers
        } else {
            let [n, distinct, runs] = numbers[..] else {
                panic!("{line}")
            };
            let mut random = Random::new((n * 7 + distinct + runs) as u64);
            let mut keys: Vec<i32> = (0..n)
                .map(|_| random.below(distinct as usize) as i32)
                .collect();
            if runs == 1 {
                keys[..n as usize * 3 / 4].sort();
            }
            keys
        };
        assert_eq!(order(&keys), digest, "{input}");
    }
}
