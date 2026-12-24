use std::time::Duration;

use caudalis_fp_agent::DeviceKind;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};

use crate::{Endpoint, History, LinkProfile, NodeClock, Rng, Violation, World, WorldConfig, check};

/// The outcome of one random run.
#[derive(Clone, Debug)]
pub struct Report {
    /// The seed that reproduces it.
    pub seed: u64,
    /// What happened.
    pub history: History,
    /// The rules it broke. Empty for a good run.
    pub violations: Vec<Violation>,
}

/// Runs a random workload under random faults, and checks the history.
///
/// The seed decides everything: how bad the network and the clocks are, what the operators
/// ask for, and when epochs change and agents restart.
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
    let mut world = World::new(WorldConfig::small(links), rng.bits());
    for field in world.field_names() {
        let clock = NodeClock {
            offset_ms: rng.between(0, 1_000) as i64 - 500,
            drift_ppm: rng.between(0, 400) as i64 - 200,
        };
        world.set_field_clock(&field, clock);
        world.note(format!("{field} has {clock:?}"));
    }
    world.note(format!("{links:?}"));

    let mut at = Duration::ZERO;
    while at < Duration::from_secs(60) {
        at += Duration::from_millis(rng.between(0, 1_500));
        world.after(at, random_step);
    }
    // Long enough for every message to arrive and every command to expire.
    world.run_for(Duration::from_secs(120));
    let history = world.finish();
    let violations = check(&history);
    Report {
        seed,
        history,
        violations,
    }
}

fn random_step(world: &mut World) {
    match world.rng.between(0, 99) {
        0..=3 => world.new_epoch(),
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
            let node = Endpoint::new("a1");
            world.net.cut(&node, &field);
            world.note(format!("link {node} to {field} cut"));
            world.after(duration, move |world| {
                world.net.heal(&node, &field);
                world.note(format!("link {node} to {field} healed"));
            });
        }
    }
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
