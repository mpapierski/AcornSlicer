//! Stable-Rust throughput baseline. The fixtures are synthetic and portable.
//! Includes scanner, AST construction, dependency discovery, regex compilation
//! and drop. Source creation, schema binding and rendering are outside the timer.
use gcode_template::{Dialect, Template};
use std::{
    hint::black_box,
    sync::Arc,
    time::{Duration, Instant},
};

fn measure(label: &str, source: Arc<str>) {
    let parse = || {
        black_box(Template::compile(black_box(source.clone()), Dialect::BambuStudio).unwrap());
    };
    parse();
    let budget = if cfg!(debug_assertions) {
        Duration::ZERO
    } else {
        Duration::from_secs(1)
    };
    let start = Instant::now();
    let mut count = 0u64;
    let elapsed = loop {
        for _ in 0..16 {
            parse();
        }
        count += 16;
        let elapsed = start.elapsed();
        if elapsed >= budget {
            break elapsed;
        }
    };
    let rate = count as f64 / elapsed.as_secs_f64();
    println!(
        "{label:16} {:6} B  {rate:10.0} templates/s  {:8.2} MiB/s  {:8.2} µs/template",
        source.len(),
        rate * source.len() as f64 / (1024. * 1024.),
        1e6 / rate
    );
}

fn main() {
    let layer = include_str!("../tests/fixtures/layer.gcode");
    let single = include_str!("../tests/fixtures/single.gcode");
    let dual = include_str!("../tests/fixtures/dual.gcode");
    measure("layer", layer.into());
    measure("single + regex", single.into());
    measure("dual", dual.into());
    measure("large startup", dual.repeat(32).into());
}
