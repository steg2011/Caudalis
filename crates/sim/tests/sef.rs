//! Spec 030: the simulator on the South Eastern Freeway.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_control::{Incident, IncidentKind};
use caudalis_proto::DeviceId;
use caudalis_sim::{LinkProfile, World, WorldConfig, check, run_sef_seed};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// AC5: every sign and station of the road is on the cabinet that the road version names.
#[test]
fn the_world_has_the_whole_corridor() {
    let config = WorldConfig::sef(LinkProfile::steady(20));
    let on_road: BTreeSet<DeviceId> = config.road.signs().cloned().collect();
    let canary = config.road.canary.clone().unwrap();
    let wired: BTreeSet<DeviceId> = config
        .fields
        .values()
        .flat_map(|f| f.keys())
        .cloned()
        .collect();
    assert!(wired.contains(&canary) && !on_road.contains(&canary));
    assert_eq!(wired.len(), on_road.len() + 1);
    assert!(wired.is_superset(&on_road));
    let stations = config.stations.values().map(BTreeSet::len).sum::<usize>();
    assert_eq!((config.fields.len(), stations), (3, 10));
}

/// A plan over the real distances reaches every sign, and leaves none behind.
#[test]
fn inv_12_19_a_plan_on_the_descent_comes_and_goes() {
    let mut world = World::new(WorldConfig::sef(LinkProfile::steady(20)), 1);
    world.run_for(seconds(4));
    let before: Vec<_> = world
        .devices()
        .into_iter()
        .map(|(d, _)| world.showing(d.as_str()))
        .collect();
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: "sef-inbound".into(),
        position_m: 73_740 - 5_000,
        blocked_lanes: [1].into(),
    };
    let node = world.controller().unwrap();
    let (id, proposal) = world.propose(&node, incident).unwrap();
    assert_eq!(proposal.devices.len(), 10);
    let plan = world.confirm(&node, id, false).unwrap();
    world.run_for(seconds(2));
    for (device, proposed) in &proposal.devices {
        assert_eq!(
            world.showing(device.as_str()).as_ref(),
            Some(&proposed.value),
            "{device}"
        );
    }
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(2));
    let after: Vec<_> = world
        .devices()
        .into_iter()
        .map(|(d, _)| world.showing(d.as_str()))
        .collect();
    assert_eq!(before, after);
    assert_eq!(check(&world.finish()), []);
}

/// AC5: random operators, traffic and faults on the corridor.
#[test]
fn random_runs_on_the_corridor_break_no_rule() {
    for seed in 0..12 {
        let report = run_sef_seed(seed, None);
        assert!(
            report.violations.is_empty(),
            "seed {seed}: {:?}",
            report.violations
        );
        // Plans were really tried on it.
        assert!(report.history.to_string().contains("VSS-"));
    }
}
