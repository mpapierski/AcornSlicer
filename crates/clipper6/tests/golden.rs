// SPDX-License-Identifier: AGPL-3.0-only
//! Replays cases whose results came from Bambu Studio's own code, see `oracle/golden.sh`.
#[path = "../oracle/ops.rs"]
mod ops;

/// Replays every case of `file` and returns how many there are.
fn replay(file: &str) -> usize {
    let words = |line: &str| -> Vec<i32> {
        line.split(' ')
            .map(|w| w.parse().expect("a word"))
            .collect()
    };
    let mut lines = file
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.starts_with('#'));
    let mut count = 0;
    while let Some((number, case)) = lines.next() {
        let (_, result) = lines.next().expect("a result for every case");
        assert!(
            ops::run(&words(case)) == words(result),
            "case on line {} differs",
            number + 1
        );
        count += 1;
    }
    count
}

#[test]
fn results_equal_those_of_studio() {
    let count = replay(include_str!("golden.txt"));
    assert!(count > 300, "{count} cases");
}

#[test]
fn offsets_past_32_bits_wrap_as_compiled() {
    assert_eq!(replay(include_str!("overflow.txt")), 1);
}
