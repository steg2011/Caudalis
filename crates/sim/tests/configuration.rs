//! Spec 011: versions of the road, one site after the other.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, fixture};
use caudalis_core::ShadowCounts;
use caudalis_fp_agent::Reading;
use caudalis_proto::DeviceId;
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_sim::{LinkProfile, World, WorldConfig, check, road_version};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// A corridor with free traffic.
fn world() -> World {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    for station in world.stations() {
        let free = Reading {
            vehicles: 40,
            speed_kmh: 98,
            occupancy_permille: 100,
        };
        world.set_traffic(&station, Some(free));
    }
    world
}

fn version(world: &World, node: &str) -> u64 {
    world.core(&node.into()).unwrap().road().version
}

fn text(text: &str) -> Option<OutputValue> {
    Some(Value::Text(text.into()).into())
}

/// AC5: a plan shows a text on a sign that the next version does not have. The site that takes
/// over knows nothing of the sign but how to reach it.
#[test]
fn inv_18_a_plan_outlives_the_road_it_was_made_for() {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("a").ok();
    world.run_for(seconds(3));
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Accident,
        corridor: fixture::CORRIDOR.into(),
        position_m: 4_200,
        blocked_lanes: [3].into(),
    };
    let node = world.controller().unwrap();
    assert!(node.as_str().starts_with('a'));
    let (id, proposal) = world.propose(&node, incident).unwrap();
    let mut signs = proposal.devices.iter();
    let (sign, shows) = signs.find(|(id, _)| id.as_str().starts_with('m')).unwrap();
    let plan = world.confirm(&node, id, false).unwrap();
    let lacks = |version: &u64| {
        let road = road_version(world.first_road(), *version);
        !road.signs().any(|s| s == sign)
    };
    let newer = (2..=4).find(lacks).unwrap();
    let road = road_version(world.first_road(), newer);

    // Staged at the site that is not in control, and activated by a handover.
    world.run_for(seconds(1));
    world.assign_road("b", road.clone());
    world.run_for(seconds(2));
    assert_eq!((version(&world, "a1"), version(&world, "b1")), (1, newer));
    world.hand_over("b").unwrap();
    world.run_for(seconds(5));
    assert!(world.controller().unwrap().as_str().starts_with('b'));
    assert_eq!(world.showing(sign.as_str()).as_ref(), Some(&shows.value));

    // The other site keeps the sign as long as the plan does.
    world.assign_road("a", road);
    world.run_for(seconds(5));
    assert_eq!(version(&world, "a1"), 1);
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text(""));
    for node in ["a1", "a2", "b1", "b2"] {
        assert_eq!(version(&world, node), newer, "{node}");
        world.crash_node(&node.into());
        world.start_node(&node.into());
        assert_eq!(version(&world, node), newer, "{node} after a restart");
    }
    world.run_for(seconds(20));
    assert_eq!(check(&world.finish()), []);
}

/// AC5: an override on a sign that the version does not have can still be released.
#[test]
fn an_override_outlives_the_road_as_well() {
    let mut world = world();
    world.run_for(seconds(2));
    let road = road_version(world.first_road(), 2);
    let left_out = |sign: &&DeviceId| !road.signs().any(|s| s == *sign);
    let sign = world.first_road().signs().find(left_out).unwrap().clone();
    assert!(world.operator_command(&sign, text("FOG").unwrap()));
    world.run_for(seconds(1));
    world.load_road(road);
    world.run_for(seconds(5));
    assert_eq!(world.showing(sign.as_str()), text("FOG"));
    assert_eq!(version(&world, "a1"), 1);
    assert!(world.operator_release(&sign));
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text(""));
    assert_eq!(version(&world, "a1"), 2);
    assert_eq!(check(&world.finish()), []);
}

/// AC6: the gate opens for a new version, and names what nobody could compare.
#[test]
fn inv_30_the_gate_opens_for_a_new_version() {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("a").ok();
    let counts = |world: &World| -> ShadowCounts {
        let core = world.core(&"b1".into()).unwrap();
        core.shadow_counts(core.release())
    };
    // Only the number is another one.
    let mut road = world.first_road().clone();
    road.version = 9;
    world.assign_road("b", road);
    world.run_for(seconds(60));
    assert_eq!(version(&world, "b1"), 9);
    let same = counts(&world);
    assert!(same.may_take_over(4), "{same:?}");
    assert_eq!((same.skipped, same.changed), (0, BTreeSet::new()));
    // A station and a sign are gone.
    let road = road_version(world.first_road(), 2);
    world.assign_road("b", road);
    world.run_for(seconds(1));
    assert!(!counts(&world).may_take_over(1));
    world.run_for(seconds(60));
    let other = counts(&world);
    assert!(other.may_take_over(4), "{other:?}");
    assert_eq!(other.changed, BTreeSet::from([fixture::CORRIDOR.into()]));
    assert_eq!(check(&world.finish()), []);
}
