//! Command line for the simulator. `just sim` and `just sim-replay` call it.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use caudalis_sim::{
    Mix, Report, SCENARIOS, run_scenario, run_seed_with, run_sef_seed, run_sharing_seed,
};

const USAGE: &str = "usage: caudalis-sim run [SEEDS]
       caudalis-sim replay SEED [SCENARIO]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let number = |text: &str| text.parse::<u64>().ok();
    match args.as_slice() {
        ["run"] => run(5_000),
        ["run", seeds] => number(seeds).map_or_else(usage, run),
        ["replay", seed] => number(seed).map_or_else(usage, |seed| replay(RANDOM, seed)),
        ["replay", seed, name] => number(seed).map_or_else(usage, |seed| replay(name, seed)),
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    let names: Vec<_> = SCENARIOS.iter().map(|s| s.name).collect();
    eprintln!(
        "scenarios: {}, {SEF}, {SHARING}, {RANDOM}",
        names.join(", ")
    );
    ExitCode::from(2)
}

/// The name of the random workload, beside the names of the scenarios.
const RANDOM: &str = "random";

/// The random workload on the South Eastern Freeway (spec 030).
const SEF: &str = "sef";

/// The random workload with signs that several field processors can drive (spec 042).
const SHARING: &str = "sharing";

/// Added to a name to have some machines on another release. The seed decides which.
const MIXED: &str = "-mixed";

fn run_one(name: &str, seed: u64) -> Option<Report> {
    let mix = Mix::ALL[(seed % Mix::ALL.len() as u64) as usize];
    let (name, mix) = match name.strip_suffix(MIXED) {
        Some(name) => (name, Some(mix)),
        None => (name, None),
    };
    if name == RANDOM {
        return Some(run_seed_with(seed, mix));
    }
    if name == SEF {
        return Some(run_sef_seed(seed, mix));
    }
    if name == SHARING {
        // The release before knows nothing of this.
        return Some(run_sharing_seed(seed));
    }
    let scenario = SCENARIOS.iter().find(|s| s.name == name)?;
    Some(run_scenario(scenario, seed, mix))
}

/// Runs the random workload over many seeds, and every scenario and the freeway over a tenth as
/// many, and shared signs over half as many. Runs a fifth of the random seeds, and a fiftieth of the others', again on mixed releases.
/// Uses one thread per core. Each run is single-threaded, so the result does not depend on how
/// they are shared out.
fn run(seeds: u64) -> ExitCode {
    let mut jobs: Vec<(String, u64)> = Vec::new();
    let mut add = |name: &str, seeds| {
        jobs.extend((0..seeds).map(|seed| (name.to_owned(), seed)));
    };
    for scenario in &SCENARIOS {
        add(scenario.name, seeds.div_ceil(10));
        add(&format!("{}{MIXED}", scenario.name), seeds.div_ceil(50));
    }
    add(SEF, seeds.div_ceil(10));
    add(&format!("{SEF}{MIXED}"), seeds.div_ceil(50));
    add(SHARING, seeds.div_ceil(2));
    add(RANDOM, seeds);
    add(&format!("{RANDOM}{MIXED}"), seeds.div_ceil(5));

    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let worst = Mutex::new(BTreeMap::<String, Duration>::new());
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some((name, seed)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Some(report) = run_one(name, *seed) else {
                        continue;
                    };
                    if let Some(gap) = report.interruption
                        && let Ok(mut worst) = worst.lock()
                    {
                        let entry = worst.entry(name.clone()).or_default();
                        *entry = gap.max(*entry);
                    }
                    if let Some(violation) = report.violations.into_iter().next()
                        && let Ok(mut failures) = failures.lock()
                    {
                        failures.push((name.clone(), *seed, violation));
                    }
                }
            });
        }
    });
    let mut failures = failures
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    failures.sort_by_key(|(name, seed, _)| (name.clone(), *seed));
    for (name, seed, violation) in failures.iter().take(20) {
        println!("{name} seed {seed}: {violation}");
    }
    let worst = worst
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (name, gap) in &worst {
        println!("{name}: control interrupted for {gap:?} at worst");
    }
    println!("{} runs, {} failed", jobs.len(), failures.len());
    match failures.first() {
        None => ExitCode::SUCCESS,
        Some((name, seed, _)) => {
            println!("replay the first with: just sim-replay {seed} {name}");
            ExitCode::FAILURE
        }
    }
}

fn replay(name: &str, seed: u64) -> ExitCode {
    let Some(report) = run_one(name, seed) else {
        return usage();
    };
    print!("{}", report.history);
    if report.violations.is_empty() {
        println!("{name} seed {seed}: no violations");
        return ExitCode::SUCCESS;
    }
    for violation in &report.violations {
        println!("{name} seed {seed}: {violation}");
    }
    ExitCode::FAILURE
}
