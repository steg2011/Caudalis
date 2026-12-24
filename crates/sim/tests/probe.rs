//! Spec 013: what a probe sees while things break.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_sim::{Endpoint, LinkProfile, WITNESS, World, WorldConfig, check};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn world(seed: u64) -> World {
    let config = WorldConfig::small(LinkProfile::steady(20)).with_canary();
    let mut world = World::new(config, seed);
    world.run_for(seconds(10));
    world
}

type Ways = BTreeSet<String>;

/// A probe of each site at once. Returns the sites through which each was answered in time, or
/// nothing if it failed.
fn probe(world: &mut World) -> [Ways; 2] {
    let sent = ["a", "b"].map(|site| world.probe(site));
    world.run_for(Duration::from_millis(900));
    sent.map(|sent| {
        let probe = sent.and_then(|(node, id)| world.probed(&node, &id).cloned());
        let ways = probe.filter(|probe| probe.applied).map(|p| p.ways);
        let ways = ways.unwrap_or_default().into_iter();
        ways.map(|site| site.as_str().to_owned()).collect()
    })
}

/// Probes once a second for so long. Returns how many of each site's failed in a row at worst.
fn worst(world: &mut World, count: u64) -> [u64; 2] {
    let (mut worst, mut now) = ([0, 0], [0, 0]);
    for _ in 0..count {
        for (site, ways) in probe(world).iter().enumerate() {
            now[site] = if ways.is_empty() { now[site] + 1 } else { 0 };
            worst[site] = worst[site].max(now[site]);
        }
        world.run_for(Duration::from_millis(100));
    }
    worst
}

/// Neither site was without an answer for more than 5 s, though something broke.
fn assert_short(lost: [u64; 2], what: &str) {
    assert!(
        lost.iter().all(|lost| (1..=5).contains(lost)),
        "{lost:?} s after the loss of {what}"
    );
}

/// AC1, AC2 and INV-08.
#[test]
fn inv_02_08_a_probe_goes_through_both_sites_and_changes_nothing() {
    let mut world = world(1);
    let both: Ways = ["a", "b"].map(str::to_owned).into();
    let node = world.controller().unwrap();
    let events = world.core(&node).unwrap().replica().extent().clone();
    for _ in 0..100 {
        assert_eq!(probe(&mut world), [both.clone(), both.clone()]);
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
    let one: Ways = ["a".to_owned()].into();
    assert_eq!(probe(&mut world), [one.clone(), one]);
    let history = world.finish();
    assert_eq!(check(&history), []);
}

fn nodes(site: &str) -> [Endpoint; 2] {
    ["1", "2"].map(|n| Endpoint::new(format!("{site}{n}")))
}

/// The site in control and the other one, and which of the two counts of [`worst`] is whose.
fn sites(world: &World) -> [(&'static str, usize); 2] {
    match world.controller().unwrap().as_str().starts_with('a') {
        true => [("a", 0), ("b", 1)],
        false => [("b", 1), ("a", 0)],
    }
}

/// AC3: with one thing broken at a time, in every order of who had control.
#[test]
fn inv_26_probes_miss_no_more_than_five_seconds() {
    for seed in 0..6 {
        let mut world = world(seed);
        assert_eq!(worst(&mut world, 30), [0, 0], "nothing was wrong");
        let node = world.controller().unwrap();
        world.crash_node(&node);
        assert_short(worst(&mut world, 20), "a node");
        world.start_node(&node);
        world.run_for(seconds(20));

        let [_, (other, _)] = sites(&world);
        world.hand_over(other).unwrap();
        // A probe that comes in the moment of the handover may be lost (INV-28).
        let lost = worst(&mut world, 10);
        assert!(lost.iter().all(|lost| *lost <= 1), "a planned handover");

        // The site in control is cut off from the other one and from the witness.
        let [(active, cut_off), (standby, beside)] = sites(&world);
        for away in [&nodes(standby)[..], &[WITNESS.into()]] {
            world.set_cut(&nodes(active), away, true);
        }
        let lost = worst(&mut world, 20);
        assert!((1..=5).contains(&lost[beside]), "{lost:?}");
        // Whoever sits at the site that is cut off cannot work (spec 013, A9).
        assert!(lost[cut_off] >= 15, "{lost:?}");
        for away in [&nodes(standby)[..], &[WITNESS.into()]] {
            world.set_cut(&nodes(active), away, false);
        }
        assert!(worst(&mut world, 20).iter().all(|lost| *lost <= 5));

        // Only the link between the two sites: control stays where it is (INV-27).
        let [(active, here), (standby, away)] = sites(&world);
        world.set_cut(&nodes(active), &nodes(standby), true);
        let lost = worst(&mut world, 20);
        assert_eq!((lost[here], lost[away]), (0, 20));
        world.set_cut(&nodes(active), &nodes(standby), false);
        world.run_for(seconds(5));
        assert_eq!(worst(&mut world, 10), [0, 0]);

        let [(active, _), (_, left)] = sites(&world);
        for node in nodes(active) {
            world.crash_node(&node);
        }
        let lost = worst(&mut world, 20);
        assert!(
            (1..=5).contains(&lost[left]),
            "{lost:?} s after the loss of a site"
        );
        assert_eq!(check(&world.finish()), []);
    }
}
