//! Spec 013: what a probe sees while things break.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_sim::{LinkProfile, WITNESS, World, WorldConfig, check};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn world(seed: u64) -> World {
    let config = WorldConfig::small(LinkProfile::steady(20)).with_canary();
    let mut world = World::new(config, seed);
    world.run_for(seconds(10));
    world
}

/// One probe. Returns the sites through which it was answered in time, or nothing if it failed.
fn probe(world: &mut World) -> BTreeSet<String> {
    let sent = world.probe();
    world.run_for(Duration::from_millis(900));
    let probe = sent.and_then(|(node, id)| world.probed(&node, &id).cloned());
    let ways = probe.filter(|probe| probe.applied).map(|p| p.ways);
    let ways = ways.unwrap_or_default().into_iter();
    ways.map(|site| site.as_str().to_owned()).collect()
}

/// Probes once a second for so long. Returns how many failed in a row at worst.
fn worst(world: &mut World, count: u64) -> u64 {
    let (mut worst, mut now) = (0, 0);
    for _ in 0..count {
        now = if probe(world).is_empty() { now + 1 } else { 0 };
        worst = worst.max(now);
        world.run_for(Duration::from_millis(100));
    }
    assert_eq!(now, 0, "it never came back");
    worst
}

/// AC1, AC2 and INV-08.
#[test]
fn inv_02_08_a_probe_goes_through_both_sites_and_changes_nothing() {
    let mut world = world(1);
    let both: BTreeSet<_> = ["a", "b"].map(str::to_owned).into();
    let node = world.controller().unwrap();
    let events = world.core(&node).unwrap().replica().extent().clone();
    for _ in 0..100 {
        assert_eq!(probe(&mut world), both);
        world.run_for(Duration::from_millis(100));
    }
    assert_eq!(
        world.showing("canary"),
        Some(Value::Text("CANARY".into()).into())
    );
    let core = world.core(&node).unwrap();
    assert_eq!(core.replica().extent(), &events);
    let desk = core.commander().desk().unwrap();
    assert!(desk.sent().is_empty() && desk.probes().len() <= 20);
    // Nobody else may set it.
    let canary = DeviceId::new("canary");
    assert!(!world.operator_command(&canary, Value::Text("FOG".into()).into()));

    // One way is enough, and the probe says which it is.
    let fields = world.field_names();
    world.set_cut(&["b1".into(), "b2".into()], &fields, true);
    world.run_for(seconds(10));
    assert_eq!(probe(&mut world), ["a".to_owned()].into());
    let history = world.finish();
    assert_eq!(check(&history), []);
}

/// AC3: with one thing broken at a time, in every order of who had control.
#[test]
fn inv_26_probes_miss_no_more_than_five_seconds() {
    for seed in 0..6 {
        let mut world = world(seed);
        assert_eq!(worst(&mut world, 30), 0, "nothing was wrong");
        let node = world.controller().unwrap();
        world.crash_node(&node);
        let lost = worst(&mut world, 20);
        assert!((1..=5).contains(&lost), "{lost} s after the loss of a node");
        world.start_node(&node);
        world.run_for(seconds(20));

        let site = &world.controller().unwrap().as_str()[..1].to_owned();
        let other = if site == "a" { "b" } else { "a" };
        world.hand_over(other).unwrap();
        // A probe that comes in the moment of the handover may be lost (INV-28).
        assert!(worst(&mut world, 10) <= 1, "a planned handover");

        // The site in control is cut off from the other one and from the witness.
        let here = [
            format!("{other}1").as_str().into(),
            format!("{other}2").as_str().into(),
        ];
        let there = [
            format!("{site}1").as_str().into(),
            format!("{site}2").as_str().into(),
        ];
        for away in [&there[..], &[WITNESS.into()]] {
            world.set_cut(&here, away, true);
        }
        let lost = worst(&mut world, 20);
        assert!(
            (1..=5).contains(&lost),
            "{lost} s after the loss of the network"
        );
        for away in [&there[..], &[WITNESS.into()]] {
            world.set_cut(&here, away, false);
        }
        world.run_for(seconds(20));

        let other = &world.controller().unwrap().as_str()[..1].to_owned();
        for node in ["1", "2"] {
            world.crash_node(&format!("{other}{node}").as_str().into());
        }
        let lost = worst(&mut world, 20);
        assert!((1..=5).contains(&lost), "{lost} s after the loss of a site");
        assert_eq!(check(&world.finish()), []);
    }
}
