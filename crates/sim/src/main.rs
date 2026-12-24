//! Command line for the simulator. `just sim` and `just sim-replay` call it.

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use caudalis_sim::run_seed;

const USAGE: &str = "usage: caudalis-sim run [SEEDS [FIRST]] | caudalis-sim replay SEED";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let number = |text: &str| text.parse::<u64>().ok();
    match args.as_slice() {
        ["run"] => run(2_000, 0),
        ["run", seeds] if number(seeds).is_some() => run(number(seeds).unwrap_or(0), 0),
        ["run", seeds, first] => match (number(seeds), number(first)) {
            (Some(seeds), Some(first)) => run(seeds, first),
            _ => usage(),
        },
        ["replay", seed] => number(seed).map_or_else(usage, replay),
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// Runs many seeds, one thread per core. Each run is single-threaded, so the result does
/// not depend on how the seeds are shared out.
fn run(seeds: u64, first: u64) -> ExitCode {
    let next = AtomicU64::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= seeds {
                        break;
                    }
                    let report = run_seed(first.wrapping_add(index));
                    if let Some(violation) = report.violations.into_iter().next()
                        && let Ok(mut failures) = failures.lock()
                    {
                        failures.push((report.seed, violation));
                    }
                }
            });
        }
    });
    let mut failures = failures
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    failures.sort_by_key(|(seed, _)| *seed);
    for (seed, violation) in failures.iter().take(20) {
        println!("seed {seed}: {violation}");
    }
    println!("{seeds} seeds, {} failed", failures.len());
    match failures.first() {
        None => ExitCode::SUCCESS,
        Some((seed, _)) => {
            println!("replay the first with: just sim-replay {seed}");
            ExitCode::FAILURE
        }
    }
}

fn replay(seed: u64) -> ExitCode {
    let report = run_seed(seed);
    print!("{}", report.history);
    if report.violations.is_empty() {
        println!("seed {seed}: no violations");
        return ExitCode::SUCCESS;
    }
    for violation in &report.violations {
        println!("seed {seed}: {violation}");
    }
    ExitCode::FAILURE
}
