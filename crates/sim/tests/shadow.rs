//! Spec 006: queue protection in shadow at every node, and the comparison between nodes.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_control::{SpeedRules, fixture};
use caudalis_core::Alarm;
use caudalis_fp_agent::Reading;
use caudalis_sim::{Endpoint, Event, LinkProfile, World, WorldConfig, check};

const NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];

fn traffic(speed_kmh: u32) -> Option<Reading> {
    Some(Reading {
        vehicles: 40,
        speed_kmh,
        occupancy_permille: 100,
    })
}

/// A corridor with free traffic, and a queue at station 7 from 20 s on.
fn world() -> World {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    for station in world.stations() {
        world.set_traffic(&station, traffic(98));
    }
    world.after(seconds(20), |world| {
        world.set_traffic(&"d7".into(), traffic(20));
    });
    world
}

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn limits(world: &World, node: &str) -> Vec<(String, u32)> {
    let core = world.core(&node.into()).unwrap();
    let limits = core.shadow_limits(&fixture::CORRIDOR.into()).iter();
    limits.map(|l| (l.device_id.clone(), l.kmh)).collect()
}

fn mismatches(world: &World) -> Vec<(Endpoint, Duration)> {
    let history = world.history();
    let entries = history.entries.iter();
    let found = entries.filter_map(|entry| match &entry.event {
        Event::Alarm {
            node,
            alarm: Alarm::ShadowMismatch { .. },
        } => Some((node.clone(), entry.at.since(history.start))),
        _ => None,
    });
    found.collect()
}

/// INV-32, spec 006 A1: a queue makes every node work out the same limits, and nobody tells
/// a sign.
#[test]
fn inv_30_32_every_node_sees_the_queue_and_commands_nothing() {
    let mut world = world();
    world.run_for(seconds(60));
    let expected = [("s6".to_owned(), 80), ("s7".to_owned(), 60)];
    for node in NODES {
        assert_eq!(limits(&world, node), expected, "{node}");
    }
    let holder = world.holder().unwrap();
    for node in NODES.map(Endpoint::new) {
        let counts = world.core(&node).unwrap().shadow_counts();
        assert_eq!(counts.may_take_over(4), node != holder, "{node} {counts:?}");
        assert_eq!((counts.mismatched, counts.skipped), (0, 0));
    }
    let history = world.finish();
    let issued = |e: &Event| matches!(e, Event::Issued { .. });
    assert!(!history.entries.iter().any(|e| issued(&e.event)));
    assert_eq!(check(&history), []);
}

/// A7: a node that takes over goes on from what it has measured itself.
#[test]
fn inv_30_a_takeover_changes_no_limit() {
    let mut world = world();
    world.run_for(seconds(60));
    let before = limits(&world, "b1");
    assert_ne!(before, []);
    let old = world.holder().unwrap();
    world.crash_node(&old);
    world.run_for(seconds(20));
    let new = world.holder().unwrap();
    assert_ne!(new, old);
    assert_eq!(limits(&world, new.as_str()), before);
    let mut others = NODES.map(Endpoint::new).into_iter();
    let other = others.find(|n| *n != old && *n != new).unwrap();
    let steps = world.core(&other).unwrap().shadow_counts().compared;
    world.run_for(seconds(20));
    assert!(world.core(&other).unwrap().shadow_counts().compared > steps);
    assert_eq!(check(&world.finish()), []);
}

/// ADR 0011: the standby site is upgraded to a release with a mistake in it.
#[test]
fn inv_30_a_standby_with_another_answer_is_found_and_kept_out() {
    let mut world = world();
    world.run_for(seconds(15));
    let holder = world.holder().unwrap();
    let standby = if holder.as_str().starts_with('a') {
        "b1"
    } else {
        "a1"
    };
    let standby = Endpoint::new(standby);
    world.crash_node(&standby);
    let wrong = SpeedRules {
        limit_kmh: 70,
        ..SpeedRules::default()
    };
    world.set_speed_rules(&standby, wrong);
    world.start_node(&standby);
    world.run_for(seconds(4));
    // As long as traffic is free, there is no difference to see.
    assert_eq!(mismatches(&world), []);
    world.run_for(seconds(41));
    let found = mismatches(&world);
    // Once, though it differs in every round.
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, standby);
    let after = found[0].1 - seconds(20);
    assert!(after <= seconds(35), "after {after:?}");
    for node in NODES.map(Endpoint::new) {
        let counts = world.core(&node).unwrap().shadow_counts();
        let good = node != standby && node != holder;
        assert_eq!(counts.may_take_over(3), good, "{node} {counts:?}");
    }
    assert_eq!(check(&world.finish()), []);
}
