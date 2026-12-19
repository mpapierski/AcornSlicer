//! Constrain the opaque part of the firmware program to the X1C 0.4 mm
//! single-filament procedures measured in Studio 02.09.02.62. The independent
//! scripts/check-x1c-plate.py comparison reproduces both digests.
use pipeline::{Result, Stage};
use sha2::{Digest, Sha256};
use slicer::{Gcode, procedures::HookKind};
use std::fmt::Write;

const START: &str = "59035f0c92ea0f6f6f0154d33cee17d150b74ca12886af4658e8bfb2a9648dde";
const END: &str = "425ecd20d0c3a2d0531b511b3b35ed51fb7312b1418f9baba2358f1818103ff9";

#[derive(Default, Hash)]
pub(super) struct Commands {
    start: Vec<String>,
    filament: Vec<String>,
    end: Vec<String>,
    unexpected: bool,
}

pub(super) fn commands(code: &Gcode) -> Commands {
    let mut result = Commands::default();
    for (i, src) in code.procedure_lines() {
        let line = code
            .line(i)
            .expect("procedure source line")
            .split(';')
            .next()
            .unwrap();
        if line.trim().is_empty() {
            continue;
        }
        let group = match src.call.kind {
            HookKind::MachineStart => &mut result.start,
            HookKind::FilamentStart => &mut result.filament,
            HookKind::MachineEnd => &mut result.end,
            // Check X1C validates every layer pair, call order and count.
            HookKind::LayerChange => continue,
            HookKind::TimeLapse | HookKind::FilamentEnd => {
                result.unexpected = true;
                continue;
            }
        };
        // Do not collapse embedded control characters into permitted spaces.
        if line.bytes().any(|b| b != b'\t' && !(32..127).contains(&b)) {
            result.unexpected = true;
        }
        group.push(line.split_ascii_whitespace().collect::<Vec<_>>().join(" "));
    }
    result
}

fn stamp(lines: &[String]) -> String {
    let mut hash = Sha256::new();
    for line in lines {
        hash.update(line.as_bytes());
        hash.update(b"\n");
    }
    let mut out = String::with_capacity(64);
    for b in hash.finalize() {
        write!(&mut out, "{b:02x}").unwrap();
    }
    out
}

#[derive(Hash)]
pub(super) struct Review {
    pub top_um: i64,
}

impl Stage for Review {
    type Input = Commands;
    type Output = ();
    const NAME: &'static str = "Plate procedures";
    fn settings(&self) -> String {
        "X1 Carbon · Studio 02.09.02.62 · single filament".into()
    }
    fn run(&self, c: &Commands) -> Result<()> {
        if c.unexpected || c.filament != ["M106 P3 S150", "M142 P1 R35 S40"] {
            return Err("Unreviewed X1C filament or camera commands".into());
        }
        let mut start = c.start.clone();
        // Check X1C has already matched exactly four finite XYIJ words to the
        // independently derived bounds on every leveling branch.
        if start.len() != 514 || !start[181].starts_with("G29 A ") {
            return Err("Unreviewed X1C startup sequence".into());
        }
        start[181] = "G29 A X* Y* I* J*".into();
        if stamp(&start) != START {
            return Err("Unreviewed X1C startup command".into());
        }

        let mut end = c.end.clone();
        if end.len() != 63 {
            return Err("Unreviewed X1C shutdown sequence".into());
        }
        let park = (self.top_um + 100_000).min(250_000);
        for (index, z, feed) in [
            (3, self.top_um + 500, " F900"),
            (32, park, " F600"),
            (33, park - 2000, ""),
        ] {
            if end[index] != format!("G1 Z{}{feed}", z as f64 / 1000.) {
                return Err("X1C parking height or speed differs from the scheduled lift".into());
            }
            end[index] = format!("G1 Z*{feed}");
        }
        if stamp(&end) != END {
            return Err("Unreviewed X1C shutdown command".into());
        }
        Ok(())
    }
    fn bytes(_: &()) -> usize {
        0
    }
}
