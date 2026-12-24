use std::time::Duration;

use caudalis_fp_agent::DeviceKind;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};

use crate::{
    Endpoint, History, LinkProfile, NodeClock, Rng, Violation, WITNESS, World, WorldConfig, check,
};

/// The outcome of one random run.
#[derive(Clone, Debug)]
pub struct Report {
    /// The seed that reproduces it.
    pub seed: u64,
    /// What happened.
    pub history: History,
    /// The rules it broke. Empty for a good run.
    pub violations: Vec<Violation>,
    /// The longest interruption of control, for a run that measures it.
    pub interruption: Option<Duration>,
}

/// Runs a random workload under random faults, and checks the history.
///
/// The seed decides everything: how bad the network and the clocks are, what the operators
/// ask for, and what breaks when. Several things may be broken at once. Everything is
/// repaired well before the end, by which time some node must be in control again.
pub fn run_seed(seed: u64) -> Report {
    let mut rng = Rng::new(seed);
    let links = LinkProfile {
        min_ms: 1,
        max_ms: rng.between(1, 400),
        loss: rng.between(0, 200),
        duplicate: rng.between(0, 300),
        stall: rng.between(0, 150),
        stall_ms: rng.between(0, 20_000),
    };
    let mut config = WorldConfig::small(links);
    // The lease store's own traffic suffers too.
    config.wan = LinkProfile {
        min_ms: 5,
        max_ms: rng.between(5, 150),
        loss: rng.between(0, 100),
        duplicate: rng.between(0, 100),
        stall: rng.between(0, 100),
        stall_ms: rng.between(0, 5_000),
    };
    config.lan = LinkProfile {
        max_ms: rng.between(1, 30),
        loss: rng.between(0, 50),
        ..LinkProfile::steady(1)
    };
    let mut world = World::new(config, rng.bits());
    let mut clock = || NodeClock {
        offset_ms: rng.between(0, 1_000) as i64 - 500,
        drift_ppm: rng.between(0, 2_000) as i64 - 1_000,
    };
    for name in world.field_names() {
        world.set_field_clock(&name, clock());
    }
    for name in SITE_NODES {
        world.set_node_clock(&name.into(), clock());
    }
    world.note(format!("{links:?}"));

    let mut at = Duration::ZERO;
    while at < Duration::from_secs(60) {
        at += Duration::from_millis(rng.between(0, 1_500));
        world.after(at, random_step);
    }
    world.after(Duration::from_secs(90), World::mend_links);
    // Long enough for every message to arrive and every command to expire.
    world.run_for(Duration::from_secs(120));
    let holder = world.holder();
    let history = world.finish();
    let mut violations = check(&history);
    if holder.is_none() {
        let at = history.start + Duration::from_secs(120);
        let detail = "nobody is in control though nothing is broken".into();
        violations.push(Violation {
            rule: "no-holder",
            at,
            detail,
        });
    }
    Report {
        seed,
        history,
        violations,
        interruption: None,
    }
}

const SITE_NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];

fn random_step(world: &mut World) {
    match world.rng.between(0, 99) {
        0..=3 => site_fault(world),
        4..=11 => {
            let fields = world.field_names();
            if let Some(field) = world.rng.pick(&fields).cloned() {
                field_fault(world, field);
            }
        }
        _ => {
            let devices = world.devices();
            if let Some((device, kind)) = world.rng.pick(&devices).cloned() {
                let value = random_value(&mut world.rng, kind);
                world.operator_command(&device, value);
            }
        }
    }
}

/// Breaks one field processor for up to five seconds.
fn field_fault(world: &mut World, field: Endpoint) {
    let duration = Duration::from_millis(world.rng.between(0, 5_000));
    match world.rng.between(0, 3) {
        0 => {
            world.stop_field(&field);
            world.after(duration, move |world| world.start_field(&field));
        }
        1 => world.crash_field_on_next_command(&field, duration),
        2 => {
            world.set_disk_full(&field, true);
            world.after(duration, move |world| world.set_disk_full(&field, false));
        }
        _ => {
            let site = if world.rng.chance(500) {
                ["a1", "a2"]
            } else {
                ["b1", "b2"]
            };
            cut_for(
                world,
                duration,
                site.map(Endpoint::new).to_vec(),
                vec![field],
            );
        }
    }
}

/// Breaks a site node, the witness or a link between them for up to ten seconds.
fn site_fault(world: &mut World) {
    let duration = Duration::from_millis(world.rng.between(100, 10_000));
    let node = Endpoint::new(world.rng.pick(&SITE_NODES).copied().unwrap_or(WITNESS));
    let site_a = ["a1", "a2"].map(Endpoint::new).to_vec();
    let site_b = ["b1", "b2"].map(Endpoint::new).to_vec();
    let witness = Endpoint::new(WITNESS);
    match world.rng.between(0, 7) {
        0 => crash_for(world, duration, node),
        1 => world.pause_node(&node, duration),
        2 => crash_for(world, duration, witness),
        3 => cut_for(world, duration, site_a, site_b),
        4 => cut_for(world, duration, site_a, vec![witness]),
        // One node alone, still running: the classic split-brain.
        5 => {
            let others = SITE_NODES.map(Endpoint::new).into_iter().chain([witness]);
            let others = others.filter(|other| *other != node).collect();
            cut_for(world, duration, vec![node], others);
        }
        6 => {
            let by_ms = world.rng.between(0, 6_000) as i64 - 3_000;
            world.step_clock(&node, by_ms);
        }
        _ => {
            for node in site_b {
                crash_for(world, duration, node);
            }
        }
    }
}

fn crash_for(world: &mut World, duration: Duration, node: Endpoint) {
    world.crash_node(&node);
    world.after(duration, move |world| world.start_node(&node));
}

fn cut_for(world: &mut World, duration: Duration, left: Vec<Endpoint>, right: Vec<Endpoint>) {
    world.set_cut(&left, &right, true);
    world.after(duration, move |world| world.set_cut(&left, &right, false));
}

/// A value that suits the device. One speed in twenty is one the controller has no face for.
pub(crate) fn random_value(rng: &mut Rng, kind: DeviceKind) -> OutputValue {
    let value = match kind {
        DeviceKind::Speed if rng.chance(50) => Value::SpeedKmh(55),
        DeviceKind::Speed => Value::SpeedKmh(rng.between(3, 13) as u32 * 10),
        DeviceKind::Lane => {
            use LaneState::{Closed, MergeLeft, MergeRight, Open};
            let states = [Open, MergeLeft, MergeRight, Closed];
            Value::Lane(rng.pick(&states).copied().unwrap_or(Open).into())
        }
        DeviceKind::Message => Value::Text(format!("DELAY {} MIN", rng.between(1, 60))),
    };
    value.into()
}
