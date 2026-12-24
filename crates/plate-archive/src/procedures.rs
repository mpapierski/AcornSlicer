//! Constrain the opaque part of the firmware program to the X1C 0.4 mm
//! single-filament procedures measured in Studio 02.09.02.62. The independent
//! scripts/check-x1c-plate.py comparison reproduces both digests.
use pipeline::{Artifact, Port, Result, Stage};
use sha2::{Digest, Sha256};
use slicer::{Plan, procedures::HookKind, replay::VendorLine};
use std::fmt::Write;

const START: &str = "59035f0c92ea0f6f6f0154d33cee17d150b74ca12886af4658e8bfb2a9648dde";
const END: &str = "425ecd20d0c3a2d0531b511b3b35ed51fb7312b1418f9baba2358f1818103ff9";
/// The printer passes over it unless it records the print. Nothing in it moves the head.
const PICTURE: [&str; 6] = [
    "M622.1 S1",
    "M1002 judge_flag timelapse_record_flag",
    "M622 J1",
    "M971 S11 C10 O0",
    "M1004 S5 P1",
    "M623",
];

#[derive(Default)]
struct Commands {
    start: Vec<String>,
    filament: Vec<String>,
    end: Vec<String>,
    /// With the layer of each line.
    pictures: Vec<(usize, String)>,
    unexpected: bool,
}

fn commands(lines: &[VendorLine]) -> Commands {
    let mut result = Commands::default();
    for line in lines {
        result.unexpected |= line.invalid_ascii;
        let group = match line.kind {
            HookKind::MachineStart => &mut result.start,
            HookKind::FilamentStart => &mut result.filament,
            HookKind::MachineEnd => &mut result.end,
            HookKind::TimeLapse => {
                result.pictures.push((line.occurrence, line.text.clone()));
                continue;
            }
            HookKind::BeforeLayerChange | HookKind::LayerChange | HookKind::FilamentEnd => {
                result.unexpected = true;
                continue;
            }
        };
        group.push(line.text.clone());
    }
    result
}

pub(super) fn review(plan: &Plan) -> Option<Port<Result<()>>> {
    let lines = plan.replay.as_ref()?.hook_lines.as_ref()?;
    let height = plan
        .composition
        .as_ref()?
        .viewer
        .as_ref()?
        .derive("Layers and height", |t| (t.layers, t.max_z_um));
    Some(
        lines
            .select("Vendor commands", |lines| &lines.fixed)
            .zip(&height)
            .then(Review),
    )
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
struct Review;
impl Stage for Review {
    type Input = (Artifact<Vec<VendorLine>>, Artifact<(usize, i64)>);
    type Output = Result<()>;
    const NAME: &'static str = "Vendor policy";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "X1 Carbon · Studio 02.09.02.62 · single filament".into()
    }
    fn run(&self, (lines, height): &Self::Input) -> Result<Self::Output> {
        let (layers, top_um) = **height;
        Ok(verify(commands(lines), layers, top_um))
    }
    fn bytes(out: &Self::Output) -> usize {
        out.as_ref().err().map_or(0, String::capacity)
    }
}

fn verify(c: Commands, layers: usize, top_um: i64) -> Result<()> {
    // One picture on each layer, or none at all.
    let pictures = (0..layers).flat_map(|layer| PICTURE.map(|line| (layer, line)));
    let taken = c.pictures.iter().map(|(layer, line)| (*layer, line.as_str()));
    if c.unexpected
        || c.filament != ["M106 P3 S150", "M142 P1 R35 S40"]
        || !(c.pictures.is_empty() || taken.eq(pictures))
    {
        return Err("Unreviewed X1C filament or camera commands".into());
    }
    let mut start = c.start;
    // Check X1C has already matched exactly four finite XYIJ words to the
    // independently derived bounds on every leveling branch.
    if start.len() != 514 || !start[181].starts_with("G29 A ") {
        return Err("Unreviewed X1C startup sequence".into());
    }
    start[181] = "G29 A X* Y* I* J*".into();
    if stamp(&start) != START {
        return Err("Unreviewed X1C startup command".into());
    }

    let mut end = c.end;
    if end.len() != 63 {
        return Err("Unreviewed X1C shutdown sequence".into());
    }
    let park = (top_um + 100_000).min(250_000);
    for (index, z, feed) in [
        (3, top_um + 500, " F900"),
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
