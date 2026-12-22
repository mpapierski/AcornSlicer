// SPDX-License-Identifier: AGPL-3.0-only
//! Writes every step from an STL file to its slice loops in the format of
//! `crates/mesh/oracle`, so that `cmp` can compare the port with Studio.
//!
//! oracle_dump <part.stl> <planes, f32 little endian> <output>
//! oracle_dump planes <part.stl> <output>
//! oracle_dump cases <count> <directory>
//! oracle_dump digest <any file> <name>
//!
//! The second form writes the planes to compare: the middles of 0.2 mm layers
//! and up to 200 heights of vertices, each with its two neighbouring floats.
//! The third writes the cases of `tests/studio.rs` and `count` random ones,
//! the fourth prints a line of `tests/golden/import.txt`.
#[path = "../tests/cases/mod.rs"]
mod cases;
use cases::dump;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, stl, planes, output] = args.as_slice() else {
        panic!("usage: oracle_dump <part.stl> <planes> <output>");
    };
    if stl == "cases" {
        let write = |name: &str, stl| std::fs::write(format!("{output}/{name}.stl"), stl).unwrap();
        cases::cases()
            .into_iter()
            .for_each(|(name, stl)| write(name, stl));
        (0..planes.parse().unwrap())
            .for_each(|seed| write(&format!("random {seed}"), cases::random(seed)));
        return;
    }
    if stl == "digest" {
        println!(
            "{:016x} {output}",
            dump::digest(&std::fs::read(planes).unwrap())
        );
        return;
    }
    if stl == "planes" {
        let bytes = dump::planes(&std::fs::read(planes).unwrap());
        std::fs::write(
            output,
            bytes
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        return;
    }
    let planes: Vec<f32> = std::fs::read(planes)
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect();
    std::fs::write(output, dump::dump(&std::fs::read(stl).unwrap(), &planes)).unwrap();
}
