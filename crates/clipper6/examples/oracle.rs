// SPDX-License-Identifier: AGPL-3.0-only
//! The Rust side of the comparison with Studio's code, see `oracle/run.sh`:
//!
//! - `gen <family> <seed> <count>` writes random cases to stdout,
//! - `contours <stl>...` writes a case with the loops of every layer of the meshes,
//! - `run` reads cases from stdin and writes their results to stdout,
//! - `cmp <cases> <results>` runs the cases and compares with the results of the harness,
//! - `golden <cases> <results> <count> <words>` prints the first cases that take at most
//!   that many words together with their results, as text for `tests/golden.txt`,
//! - `families` lists what `gen` knows.
#[path = "../oracle/contours.rs"]
mod contours;
#[path = "../oracle/gen.rs"]
mod r#gen;
#[path = "../oracle/ops.rs"]
mod ops;

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

/// Result of an operation that throws in C++ and panics in Rust.
const THREW: i32 = i32::MIN;
/// Result of an operation that never returns, see `harness.cpp`.
const HUNG: i32 = i32::MIN + 1;

fn read_words(input: &mut impl Read) -> io::Result<Option<Vec<i32>>> {
    let mut len = [0; 4];
    match input.read_exact(&mut len) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let mut bytes = vec![0; 4 * u32::from_le_bytes(len) as usize];
    input.read_exact(&mut bytes)?;
    Ok(Some(
        bytes
            .as_chunks()
            .0
            .iter()
            .map(|&w| i32::from_le_bytes(w))
            .collect(),
    ))
}

fn write_words(output: &mut impl Write, words: &[i32]) -> io::Result<()> {
    output.write_all(&(words.len() as u32).to_le_bytes())?;
    words
        .iter()
        .try_for_each(|w| output.write_all(&w.to_le_bytes()))
}

fn run(case: &[i32]) -> Vec<i32> {
    catch_unwind(AssertUnwindSafe(|| ops::run(case))).unwrap_or_else(|_| vec![THREW])
}

/// `run`, giving up after a second. The thread is left behind.
fn run_limited(case: Vec<i32>) -> Vec<i32> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || sender.send(run(&case)));
    receiver
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_else(|_| vec![HUNG])
}

fn compare(cases: &str, results: &str) -> io::Result<ExitCode> {
    let mut cases = BufReader::new(File::open(cases)?);
    let mut results = BufReader::new(File::open(results)?);
    let (mut count, mut threw, mut hung, mut mismatches) = (0u64, 0u64, 0u64, 0u64);
    while let Some(case) = read_words(&mut cases)? {
        let expected = read_words(&mut results)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        let actual = if expected == [HUNG] {
            run_limited(case.clone())
        } else {
            run(&case)
        };
        threw += u64::from(expected == [THREW]);
        hung += u64::from(expected == [HUNG]);
        if actual != expected {
            mismatches += 1;
            if mismatches <= 5 {
                let at = expected
                    .iter()
                    .zip(&actual)
                    .take_while(|(a, b)| a == b)
                    .count();
                println!(
                    "case {count}: results differ at word {at} of {}",
                    expected.len()
                );
                println!("  case {case:?}\n  expected {expected:?}\n  actual {actual:?}");
            }
        }
        count += 1;
    }
    println!("{count} cases, {threw} threw, {hung} hung, {mismatches} mismatches");
    Ok(if mismatches == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn main() -> io::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut stdout = BufWriter::new(io::stdout().lock());
    match args[..] {
        ["gen", family, seed, count] => {
            let named = r#gen::FAMILIES.iter().find(|f| f.0 == family);
            let op = named.expect("a known family").1;
            let rng = r#gen::Rng(Cell::new(seed.parse().expect("a seed")));
            for _ in 0..count.parse().expect("a count") {
                write_words(&mut stdout, &r#gen::case(&rng, op))?;
            }
        }
        ["contours", ref meshes @ ..] => {
            for mesh in meshes {
                let layers = contours::layers(&std::fs::read(mesh)?);
                for (k, layer) in layers.iter().enumerate() {
                    let upper = layers.get(k + 1);
                    let lower = k.checked_sub(1).map(|k| &layers[k]);
                    let mut case = vec![r#gen::LAYER_CHAIN];
                    for loops in [Some(layer), upper, lower] {
                        let loops = loops.map_or(&[][..], Vec::as_slice);
                        case.push(loops.len() as i32);
                        for points in loops {
                            case.push(points.len() as i32);
                            case.extend(points.iter().flatten());
                        }
                    }
                    write_words(&mut stdout, &case)?;
                }
            }
        }
        ["run"] => {
            let mut stdin = BufReader::new(io::stdin().lock());
            while let Some(case) = read_words(&mut stdin)? {
                write_words(&mut stdout, &run(&case))?;
            }
        }
        ["cmp", cases, results] => {
            drop(stdout);
            return compare(cases, results);
        }
        ["golden", cases, results, count, words] => {
            let mut cases = BufReader::new(File::open(cases)?);
            let mut results = BufReader::new(File::open(results)?);
            let mut left: usize = count.parse().expect("a count");
            let limit: usize = words.parse().expect("a number of words");
            while left > 0
                && let Some(case) = read_words(&mut cases)?
            {
                let result = read_words(&mut results)?.ok_or(io::ErrorKind::UnexpectedEof)?;
                // Empty lists are zeros.
                let empty = result.iter().filter(|&&w| w == 0).count();
                if case.len() + result.len() > limit || 3 * empty > result.len() {
                    continue;
                }
                let text = |w: &[i32]| w.iter().map(i32::to_string).collect::<Vec<_>>().join(" ");
                writeln!(stdout, "{}\n{}", text(&case), text(&result))?;
                left -= 1;
            }
        }
        ["families"] => {
            for (name, _) in r#gen::FAMILIES {
                writeln!(stdout, "{name}")?;
            }
        }
        _ => panic!("see the documentation of this example"),
    }
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}
