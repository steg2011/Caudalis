//! Spec 002: lease, fencing and failover between two sites.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_proto::field::AckResult;
use caudalis_proto::field::output_value::Value;
use caudalis_sim::{
    Endpoint, Event, History, LinkProfile, SCENARIOS, WITNESS, World, WorldConfig, check,
    run_scenario,
};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn world() -> World {
    let mut world = World::new(WorldConfig::small(LinkProfile::steady(20)), 1);
    world.run_for(seconds(3));
    world
}

fn epochs(history: &History) -> Vec<u64> {
    let granted = history.entries.iter().filter_map(|e| match e.event {
        Event::Granted { epoch, .. } => Some(epoch),
        _ => None,
    });
    granted.collect()
}

/// AC6 to AC9. Ten seeds lead etcd from each member twice.
#[test]
fn inv_26_27_every_scenario_ends_as_it_should() {
    for scenario in &SCENARIOS {
        for seed in 0..10 {
            let report = run_scenario(scenario, seed);
            assert_eq!(
                report.violations,
                [],
                "just sim-replay {seed} {}",
                scenario.name
            );
        }
    }
}

/// AC3: the frozen node wakes with a command already waiting for it.
#[test]
fn inv_02_a_frozen_holder_commands_nothing_when_it_wakes() {
    let mut world = world();
    let holder = world.holder().unwrap();
    world.pause_node(&holder, seconds(6));
    world.command_from(&holder, &"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(10));
    assert_ne!(world.holder(), Some(holder.clone()));
    assert_ne!(world.holder(), None);
    let history = world.finish();
    let issued = |e: &caudalis_sim::Entry| matches!(&e.event, Event::Issued { .. });
    assert!(!history.entries.iter().any(issued));
    assert_eq!(check(&history), []);
}

/// AC2: cut off from everyone, the holder stops before its successor starts.
#[test]
fn inv_02_an_isolated_holder_stops_before_the_next_starts() {
    let mut world = world();
    let holder = world.holder().unwrap();
    let others: Vec<Endpoint> = ["a1", "a2", "b1", "b2", WITNESS].map(Endpoint::new).into();
    world.set_cut(std::slice::from_ref(&holder), &others, true);
    // Every 10 ms both the old holder and whoever else will have it are asked to command.
    for step in 0..500 {
        let holder = holder.clone();
        world.after(Duration::from_millis(step * 10), move |world| {
            world.command_from(&holder, &"speed1".into(), Value::SpeedKmh(60).into());
            world.operator_command(&"speed2".into(), Value::SpeedKmh(80).into());
        });
    }
    world.run_for(seconds(6));
    assert_ne!(world.holder(), Some(holder.clone()));
    let history = world.finish();
    assert_eq!(check(&history), []);
    let issued_by = |node: &Endpoint| {
        let mine = history.entries.iter().filter(|e| match &e.event {
            Event::Issued { node: by, .. } => by == node,
            _ => false,
        });
        mine.map(|e| e.at).collect::<Vec<_>>()
    };
    let last = *issued_by(&holder).last().unwrap();
    let granted = history
        .entries
        .iter()
        .rev()
        .find(|e| matches!(e.event, Event::Granted { .. }));
    assert!(last < granted.unwrap().at);
}

/// AC4: take the holder away again and again.
#[test]
fn inv_04_epochs_increase_over_repeated_takeovers() {
    let mut world = world();
    for _ in 0..12 {
        let holder = world.holder().unwrap();
        world.crash_node(&holder);
        world.run_for(seconds(5));
        world.start_node(&holder);
        world.run_for(seconds(1));
        assert!(world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into()));
    }
    world.run_for(seconds(1));
    let history = world.finish();
    assert_eq!(check(&history), []);
    let epochs = epochs(&history);
    assert_eq!(epochs.len(), 13);
    assert!(epochs.is_sorted_by(|a, b| a < b));
}

/// AC5: each command arrives twice, once through each site, and the second is a duplicate.
#[test]
fn inv_08_commands_travel_through_both_sites() {
    let mut world = world();
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(1));
    let decided = |world: &World| {
        let results = world
            .history()
            .entries
            .iter()
            .filter_map(|e| match e.event {
                Event::Decided { result, .. } => Some(result),
                _ => None,
            });
        results.collect::<Vec<_>>()
    };
    assert_eq!(
        decided(&world),
        [AckResult::Applied, AckResult::AlreadyApplied]
    );

    // The active site loses its route to the cabinet. One copy still arrives.
    let holder = world.holder().unwrap();
    let site = &holder.as_str()[..1];
    let nodes = [format!("{site}1"), format!("{site}2")].map(Endpoint::new);
    world.set_cut(&nodes, &["fp1".into()], true);
    world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into());
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    assert_eq!(decided(&world).len(), 3);
}

/// With no majority anywhere, nobody commands, and signs keep what they show.
#[test]
fn without_a_quorum_nobody_is_in_control() {
    let mut world = world();
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(1));
    for node in ["b1", "b2", WITNESS] {
        world.crash_node(&node.into());
    }
    world.run_for(seconds(5));
    assert_eq!(world.holder(), None);
    assert!(!world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into()));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(60).into()));
    // One member back makes three.
    world.start_node(&WITNESS.into());
    world.run_for(seconds(4));
    assert!(world.holder().is_some());
    assert_eq!(check(&world.finish()), []);
}
