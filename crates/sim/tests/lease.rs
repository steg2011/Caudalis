//! Spec 002: lease, fencing and failover between two sites.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_core::CommandStatus;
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
            let report = run_scenario(scenario, seed, None);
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

    // The active site loses its route to the cabinet. One copy still arrives, and so does
    // the reply.
    let holder = world.holder().unwrap();
    let site = &holder.as_str()[..1];
    let nodes = [format!("{site}1"), format!("{site}2")].map(Endpoint::new);
    world.set_cut(&nodes, &["fp1".into()], true);
    world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into());
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    assert_eq!(decided(&world).len(), 3);
    let settled = world
        .finish()
        .entries
        .into_iter()
        .filter_map(|e| match e.event {
            Event::Settled { status, .. } => Some(status),
            _ => None,
        });
    assert_eq!(settled.collect::<Vec<_>>(), vec![CommandStatus::Applied; 2]);
}

/// AC12: the holder's clock is set back while it is cut off. That must not give it more time.
#[test]
fn inv_02_setting_the_clock_does_not_move_the_fence() {
    for by_ms in [-3_600_000, -5_000, 5_000] {
        let mut world = world();
        let holder = world.holder().unwrap();
        world.step_clock(&holder, by_ms);
        for step in 0..500 {
            let holder = holder.clone();
            world.after(Duration::from_millis(step * 10), move |world| {
                world.command_from(&holder, &"speed1".into(), Value::SpeedKmh(60).into());
            });
        }
        // Nothing else is wrong, so it keeps the lease.
        world.run_for(seconds(2));
        assert_eq!(world.holder(), Some(holder.clone()));
        let others: Vec<Endpoint> = ["a1", "a2", "b1", "b2", WITNESS].map(Endpoint::new).into();
        world.set_cut(std::slice::from_ref(&holder), &others, true);
        world.step_clock(&holder, by_ms);
        world.run_for(seconds(6));
        assert_ne!(world.holder(), Some(holder));
        assert_eq!(check(&world.finish()), []);
    }
}

/// AC13: the field processor restarts and reconnects before the server has noticed that the
/// old connection is dead.
#[test]
fn a_quick_reconnect_leaves_a_working_session() {
    let mut world = world();
    let holder = world.holder().unwrap();
    let other = if holder.as_str().starts_with('a') {
        "b"
    } else {
        "a"
    };
    let nodes = [format!("{other}1"), format!("{other}2")].map(Endpoint::new);
    world.set_cut(&nodes, &["fp1".into()], true);
    for kmh in [50, 60, 70, 80] {
        world.stop_field(&"fp1".into());
        world.start_field(&"fp1".into());
        // Longer than a server takes to notice.
        world.run_for(seconds(3));
        world.operator_command(&"speed1".into(), Value::SpeedKmh(kmh).into());
        world.run_for(seconds(1));
        assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(kmh).into()));
    }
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

/// Spec 018, AC2: the lease store has lost everything while a plan is in force. The signs keep it,
/// and the next holder commands under an epoch that they take.
#[test]
fn inv_04_05_the_epoch_goes_on_after_the_loss_of_the_store() {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    world.run_for(seconds(3));
    // Some epochs pass.
    for to in ["b", "a", "b"] {
        world.run_for(seconds(3));
        let _ = world.hand_over(to);
    }
    world.run_for(seconds(3));
    let set = |world: &mut World, speed| {
        let sent = world.operator_command(&"s1".into(), Value::SpeedKmh(speed).into());
        assert!(
            sent,
            "{speed}: {:?} {:?}",
            world.controller(),
            epochs(world.history())
        );
        world.run_for(seconds(1));
        assert_eq!(world.showing("s1"), Some(Value::SpeedKmh(speed).into()));
    };
    set(&mut world, 60);
    world.lose_lease_store(seconds(4));
    world.run_for(seconds(3));
    assert_eq!(world.controller(), None);
    world.run_for(seconds(5));
    assert_eq!(world.showing("s1"), Some(Value::SpeedKmh(60).into()));
    set(&mut world, 50);
    let history = world.finish();
    let epochs = epochs(&history);
    assert!(
        epochs.len() >= 4 && epochs.is_sorted_by(|a, b| a < b),
        "{epochs:?}"
    );
    assert_eq!(check(&history), []);
}

/// The same, but nobody has done anything that went into the event log under the last epoch.
/// Cabinets have seen it all the same: a probe is a command, and so is what an algorithm sets.
#[test]
fn inv_04_05_an_epoch_without_events_is_not_given_out_again() {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    world.run_for(seconds(3));
    for to in ["b", "a", "b"] {
        world.run_for(seconds(3));
        let _ = world.hand_over(to);
    }
    world.run_for(seconds(3));
    let holder = world.holder().unwrap();
    assert!(world.algorithm_command(&"s1".into(), Some(Value::SpeedKmh(60).into())));
    world.run_for(seconds(1));
    // The node that knows this epoch goes, and then the store does.
    world.crash_node(&holder);
    world.lose_lease_store(seconds(4));
    world.run_for(seconds(10));
    assert!(world.algorithm_command(&"s1".into(), Some(Value::SpeedKmh(50).into())));
    world.run_for(seconds(1));
    let shown = world.showing("s1");
    let history = world.finish();
    let epochs = epochs(&history);
    assert!(epochs.is_sorted_by(|a, b| a < b), "{epochs:?}");
    assert_eq!(shown, Some(Value::SpeedKmh(50).into()));
    assert_eq!(check(&history), []);
}

/// The answer to an acquire is lost, and by the time the node hears that it has the lease, its bus is
/// gone and it may not have it (INV-24). It gives the lease back, and the other site need not wait
/// for it to run out.
#[test]
fn inv_24_26_a_lease_that_its_holder_may_not_have_goes_back_at_once() {
    // The lease store is led from the witness, so that it loses no time when the holder dies.
    let mut config = WorldConfig::small(LinkProfile::steady(20));
    config.etcd_leader = WITNESS.into();
    let mut world = World::new(config, 1);
    world.run_for(seconds(3));
    let holder = world.holder().unwrap();
    let site = holder.as_str().chars().next().unwrap();
    let peer = ["a1", "a2", "b1", "b2"].map(Endpoint::new);
    let peer = peer
        .into_iter()
        .find(|n| *n != holder && n.as_str().starts_with(site));
    let peer = peer.unwrap();
    let granted_to = |world: &World, node: &Endpoint| {
        let entries = world.history().entries.iter();
        let mut granted =
            entries.filter(|e| matches!(&e.event, Event::Granted { node: to, .. } if to == node));
        granted.next().map(|e| e.at)
    };
    // The bus of the peer stops, which it notices after two and a half seconds, and the holder dies.
    world.stop_bus(&peer, true);
    world.crash_node(&holder);
    let mut waited = 0;
    while granted_to(&world, &peer).is_none() {
        world.run_for(Duration::from_millis(1));
        waited += 1;
        assert!(waited < 2_400, "the peer did not take the lease in time");
    }
    world.lose_store_replies(&peer, true);
    world.run_for(Duration::from_millis(2_700 - waited));
    assert_eq!(world.holder(), None);
    world.lose_store_replies(&peer, false);
    let from = granted_to(&world, &peer).unwrap();
    world.run_for(seconds(3));
    let next = world.holder().unwrap();
    assert_ne!(next, peer);
    // Sooner than the lease of the peer would have run out.
    let took = granted_to(&world, &next).unwrap().since(from);
    assert!(took < seconds(2), "{took:?}");
    let history = world.finish();
    assert_eq!(check(&history), []);
}
