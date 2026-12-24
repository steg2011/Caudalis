//! Spec 001: one operator command from the core to a sign.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_core::CommandStatus;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, Command, LaneState, SourceClass};
use caudalis_sim::{Endpoint, Event, LinkProfile, World, WorldConfig, check, run_seed};

fn quiet_world() -> World {
    World::new(WorldConfig::small(LinkProfile::steady(20)), 1)
}

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// AC6: every kind of sign, all the way there and back.
#[test]
fn a_command_reaches_each_kind_of_sign_and_is_confirmed() {
    let mut world = quiet_world();
    let wanted = [
        ("speed1", Value::SpeedKmh(60)),
        ("lane2", Value::Lane(LaneState::Closed.into())),
        ("msg1", Value::Text("QUEUE AHEAD".into())),
    ];
    for (device, value) in &wanted {
        world.operator_command(&(*device).into(), value.clone().into());
    }
    world.run_for(seconds(1));
    for (device, value) in wanted {
        assert_eq!(world.showing(device), Some(value.into()), "{device}");
    }
    let history = world.finish();
    let settled = history.entries.iter().filter_map(|e| match &e.event {
        Event::Settled { status, .. } => Some(status),
        _ => None,
    });
    assert_eq!(settled.collect::<Vec<_>>(), [&CommandStatus::Applied; 3]);
    assert_eq!(check(&history), []);
}

/// AC1: the gateway stops an incomplete command, and the core hears why.
#[test]
fn inv_03_incomplete_command_never_reaches_a_field_processor() {
    let mut world = quiet_world();
    world.send_from_core(&Command {
        device_id: "speed1".into(),
        epoch: Some(1),
        sequence: Some(1),
        expires_at_ms: None,
        source_class: Some(SourceClass::Operator.into()),
        value: Some(Value::SpeedKmh(60).into()),
    });
    world.run_for(seconds(1));
    let decided = |e: &caudalis_sim::Entry| matches!(e.event, Event::Decided { .. });
    assert!(!world.history().entries.iter().any(decided));
    assert_eq!(world.showing("speed1"), None);
}

/// AC2, AC5: commands of the old epoch still in flight when a new epoch begins.
#[test]
fn inv_05_09_old_epoch_loses_to_the_new_one() {
    let mut world = quiet_world();
    let (node, field) = (Endpoint::new("a1"), Endpoint::new("fp1"));
    world
        .net
        .set_link(&node, &field, LinkProfile::steady(3_000));
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.after(seconds(1), |world| {
        world.new_epoch();
        let (node, field) = (Endpoint::new("a1"), Endpoint::new("fp1"));
        world.net.set_link(&node, &field, LinkProfile::steady(10));
        world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into());
    });
    world.run_for(seconds(10));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    assert_eq!(check(&world.finish()), []);
}

/// AC7: the agent comes back showing the same, and with its fence intact.
#[test]
fn inv_15_restart_changes_no_display() {
    let mut world = quiet_world();
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(1));
    world.restart_field(&"fp1".into());
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(60).into()));
    world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into());
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    assert_eq!(check(&world.finish()), []);
}

/// AC8: a run is a function of its seed.
#[test]
fn the_same_seed_gives_the_same_bytes() {
    for seed in 0..10 {
        assert_eq!(
            run_seed(seed).history.to_string(),
            run_seed(seed).history.to_string()
        );
    }
    assert_ne!(
        run_seed(1).history.to_string(),
        run_seed(2).history.to_string()
    );
}

/// The fast tier of the random suite. `just sim` runs many more seeds.
#[test]
fn random_runs_keep_every_invariant() {
    let mut results = BTreeSet::new();
    let mut unconfirmed = 0;
    for seed in 0..200 {
        let report = run_seed(seed);
        assert_eq!(report.violations, [], "just sim-replay {seed}");
        for entry in &report.history.entries {
            match &entry.event {
                Event::Decided { result, .. } => {
                    results.insert(*result);
                }
                Event::Settled {
                    status: CommandStatus::Unconfirmed,
                    ..
                } => unconfirmed += 1,
                _ => {}
            }
        }
    }
    // The faults must be bad enough to reach every branch of the acceptance check.
    use AckResult::{
        AlreadyApplied, Applied, ControllerRejected, Expired, StaleEpoch, StaleSequence,
    };
    let expected = [
        Applied,
        AlreadyApplied,
        StaleEpoch,
        StaleSequence,
        Expired,
        ControllerRejected,
    ];
    assert_eq!(results, BTreeSet::from(expected));
    assert!(unconfirmed > 0);
}
