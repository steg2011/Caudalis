//! Spec 011: versions of the road, one site after the other.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_control::RoadModel;
use caudalis_control::{Incident, IncidentKind, SpeedRules, fixture};
use caudalis_core::{Alarm, HandoverError, ShadowCounts};
use caudalis_fp_agent::Reading;
use caudalis_proto::DeviceId;
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_sim::{Event, LinkProfile, World, WorldConfig, check, road_version};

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

/// Spec 021, AC1 and AC2: a newer road with other rules. The node in control asks the gate, whoever
/// it is that wants the handover.
#[test]
fn inv_30_a_node_refuses_what_the_gate_refuses() {
    let mut world = World::new(
        WorldConfig {
            shadow_steps: 4,
            ..WorldConfig::corridor(LinkProfile::steady(20))
        },
        1,
    );
    for station in world.stations() {
        let slow = Reading {
            vehicles: 40,
            speed_kmh: 20,
            occupancy_permille: 100,
        };
        world.set_traffic(&station, Some(slow));
    }
    world.run_for(seconds(2));
    world.hand_over("a").ok();
    world.run_for(seconds(3));
    for node in ["b1", "b2"] {
        world.crash_node(&node.into());
        let other = SpeedRules {
            limit_kmh: 70,
            ..SpeedRules::default()
        };
        world.set_speed_rules(&node.into(), other);
        world.start_node(&node.into());
    }
    let mut road = world.first_road().clone();
    road.version = 9;
    world.assign_road("b", road);
    world.run_for(seconds(20));
    // Not enough steps, whatever the reason.
    for reason in [None, Some("new rules")] {
        let refused = world.hand_over_because("b", reason).unwrap_err();
        assert!(matches!(refused, HandoverError::Shut(_)), "{refused:?}");
    }
    world.run_for(seconds(60));
    let refused = world.hand_over("b").unwrap_err();
    assert!(matches!(refused, HandoverError::Differs(_)), "{refused:?}");
    assert!(world.controller().unwrap().as_str().starts_with('a'));
    let overridden = world.hand_over_because("b", Some("new rules")).unwrap();
    let overridden = overridden.unwrap();
    assert_eq!(overridden.reason, "new rules");
    assert_eq!(overridden.corridors, [fixture::CORRIDOR]);
    world.run_for(seconds(5));
    assert!(world.controller().unwrap().as_str().starts_with('b'));
    // The way back is open, and nothing is overridden by it.
    assert_eq!(world.hand_over_because("a", Some("back")), Ok(None));
    world.run_for(seconds(5));
    assert!(world.controller().unwrap().as_str().starts_with('a'));
    // That was for one handover.
    let refused = world.hand_over("b").unwrap_err();
    assert!(matches!(
        refused,
        HandoverError::Shut(_) | HandoverError::Differs(_)
    ));
    assert_eq!(check(&world.finish()), []);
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
        kind: IncidentKind::Collision,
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

    // Now no site has the sign, and all have to keep the way to it.
    world.assign_road("a", road);
    world.run_for(seconds(20));
    assert_eq!(version(&world, "a1"), newer);
    assert_eq!(world.showing(sign.as_str()).as_ref(), Some(&shows.value));
    // Also those that start only now, and see nothing at first.
    let lost = world.controller().unwrap();
    world.crash_node(&"a1".into());
    world.start_node(&"a1".into());
    world.crash_node(&lost);
    world.run_for(seconds(20));
    assert_ne!(world.controller().unwrap(), lost);
    world.clear_plan(&plan).unwrap();
    world.start_node(&lost);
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
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text("FOG"));
    assert_eq!(version(&world, "a1"), 2);
    assert!(world.reaches(&"a1".into(), &sign));
    assert!(world.operator_release(&sign));
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text(""));
    // Nobody can set it any more, so nobody has to reach it.
    for node in ["a1", "a2", "b1", "b2"] {
        assert!(!world.reaches(&node.into(), &sign), "{node}");
    }
    assert_eq!(check(&world.finish()), []);
}

/// AC5: a site that was away while the sign was set, and while it left the road, takes over. It
/// has seen neither.
#[test]
fn a_site_that_was_away_can_release_what_the_other_set() {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("b").ok();
    world.run_for(seconds(3));
    for node in ["a1", "a2"] {
        world.crash_node(&node.into());
    }
    world.run_for(seconds(5));
    let road = road_version(world.first_road(), 2);
    let left_out = |sign: &&DeviceId| !road.signs().any(|s| s == *sign);
    let sign = world.first_road().signs().find(left_out).unwrap().clone();
    assert!(world.operator_command(&sign, text("FOG").unwrap()));
    world.run_for(seconds(1));
    world.load_road(road);
    world.run_for(seconds(5));
    for node in ["b1", "b2"] {
        world.crash_node(&node.into());
    }
    for node in ["a1", "a2"] {
        world.start_node(&node.into());
    }
    world.run_for(seconds(20));
    let node = world.controller().unwrap();
    assert!(node.as_str().starts_with('a'));
    assert_eq!(version(&world, node.as_str()), 2);
    assert_eq!(world.showing(sign.as_str()), text("FOG"));
    assert!(world.operator_release(&sign));
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text(""));
    // The other site might still set it, as far as this one knows.
    world.run_for(seconds(60));
    assert!(world.reaches(&node, &sign));
    for node in ["b1", "b2"] {
        world.start_node(&node.into());
    }
    world.run_for(seconds(20));
    assert!(!world.reaches(&node, &sign));
    assert_eq!(check(&world.finish()), []);
}

/// A9: control comes to the site where a version is staged before anybody has compared it.
#[test]
fn a_staged_version_waits_for_a_handover() {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("a").ok();
    world.run_for(seconds(3));
    let road = road_version(world.first_road(), 2);
    world.assign_road("a", road.clone());
    world.run_for(seconds(20));
    assert_eq!([version(&world, "a1"), version(&world, "a2")], [1, 1]);
    // The other site has it too, so somebody has finished it.
    world.assign_road("b", road.clone());
    world.run_for(seconds(2));
    assert_eq!([version(&world, "a1"), version(&world, "b2")], [2, 2]);
    // Or control goes away.
    let road = road_version(world.first_road(), 3);
    world.assign_road("a", road);
    world.run_for(seconds(2));
    assert_eq!(version(&world, "a1"), 2);
    world.hand_over("b").unwrap();
    world.run_for(seconds(5));
    assert_eq!([version(&world, "a1"), version(&world, "b1")], [3, 2]);
    assert_eq!(check(&world.finish()), []);
}

/// The first sign that version 2 lacks, and that version.
fn sign_that_goes(world: &World) -> (DeviceId, RoadModel) {
    let road = road_version(world.first_road(), 2);
    let left_out = |sign: &&DeviceId| !road.signs().any(|s| s == *sign);
    let sign = world.first_road().signs().find(left_out).unwrap().clone();
    (sign, road)
}

/// The site in control fails for some seconds. The gate, which is for handovers, would refuse this.
fn take_over(world: &mut World, to: &str, away: u64) {
    assert!(matches!(world.hand_over(to), Err(HandoverError::Shut(_))));
    let failing = if to == "a" {
        ["b1", "b2"]
    } else {
        ["a1", "a2"]
    };
    for node in failing {
        world.crash_node(&node.into());
    }
    world.run_for(seconds(away));
    for node in failing {
        world.start_node(&node.into());
    }
    world.run_for(seconds(10));
    assert!(world.controller().unwrap().as_str().starts_with(to));
}

/// AC5: a node that may not take a version yet inherits a sign that its neighbour has set.
#[test]
fn a_node_knows_the_signs_of_a_version_that_it_holds_back() {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("b").ok();
    world.run_for(seconds(3));
    let (sign, road) = sign_that_goes(&world);
    world.load_road(road);
    world.run_for(seconds(30));
    assert!(!world.reaches(&"a1".into(), &sign));
    // It is away while a version with a new sign is staged and goes live.
    world.crash_node(&"a1".into());
    let mut with_sign = world.first_road().clone();
    with_sign.version = 5;
    world.assign_road("a", with_sign);
    world.run_for(seconds(20));
    // Not for long: a node that hears nobody else does not go on.
    take_over(&mut world, "a", 2);
    world.start_node(&"a1".into());
    world.run_for(seconds(20));
    assert_eq!([version(&world, "a1"), version(&world, "a2")], [2, 5]);
    assert!(world.operator_command(&sign, text("FOG").unwrap()));
    world.run_for(seconds(5));
    // Nobody else can reach the cabinets.
    let fields = world.field_names();
    world.set_cut(&["b1".into(), "b2".into()], &fields, true);
    world.crash_node(&"a2".into());
    world.run_for(seconds(20));
    assert!(world.operator_release(&sign));
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text(""));
    assert_eq!(check(&world.finish()), []);
}

/// AC5: a server of the database that lags behind does not make a node forget what it has heard.
#[test]
fn a_lagging_server_takes_no_way_away() {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("b").ok();
    world.run_for(seconds(3));
    let (sign, road) = sign_that_goes(&world);
    world.assign_road("a", road.clone());
    world.run_for(seconds(10));
    world.hand_over("a").unwrap();
    world.run_for(seconds(5));
    // Site b does not hear that it is to run the new version too.
    world.stop_replication();
    for node in ["b1", "b2"] {
        world.read_replica(&node.into(), true);
    }
    world.assign_road("b", road);
    world.run_for(seconds(20));
    for node in ["a1", "a2"] {
        world.read_replica(&node.into(), true);
    }
    world.run_for(seconds(20));
    assert_eq!([version(&world, "a1"), version(&world, "b1")], [2, 1]);
    take_over(&mut world, "b", 10);
    assert!(world.operator_command(&sign, text("FOG").unwrap()));
    world.run_for(seconds(5));
    for node in ["b1", "b2"] {
        world.crash_node(&node.into());
    }
    world.run_for(seconds(20));
    assert!(world.operator_release(&sign));
    world.run_for(seconds(20));
    assert_eq!(world.showing(sign.as_str()), text(""));
    // Everybody hears of it.
    for node in ["a1", "a2", "b1", "b2"] {
        world.read_replica(&node.into(), false);
    }
    for node in ["b1", "b2"] {
        world.start_node(&node.into());
    }
    world.run_for(seconds(40));
    for node in ["a1", "a2", "b1", "b2"] {
        assert_eq!(version(&world, node), 2);
        assert!(!world.reaches(&node.into(), &sign), "{node}");
    }
    assert_eq!(check(&world.finish()), []);
}

/// AC5: a sign that has left the road is released, and never set again.
#[test]
fn a_sign_off_the_road_can_only_be_released() {
    let mut world = world();
    world.run_for(seconds(2));
    let (sign, road) = sign_that_goes(&world);
    assert!(world.operator_command(&sign, text("FOG").unwrap()));
    world.run_for(seconds(1));
    world.load_road(road);
    world.run_for(seconds(5));
    assert!(!world.operator_command(&sign, text("ICE").unwrap()));
    assert!(world.operator_release(&sign));
    world.run_for(seconds(40));
    assert!(!world.operator_command(&sign, text("ICE").unwrap()));
    assert_eq!(world.showing(sign.as_str()), text(""));
    assert_eq!(check(&world.finish()), []);
}

/// A road where every node has forgotten a sign. Then the sign comes back, but these nodes read a
/// server of the database that lags behind.
fn sign_that_comes_back(late: &[&str]) -> (World, DeviceId) {
    let mut world = world();
    world.run_for(seconds(2));
    world.hand_over("a").ok();
    let (sign, road) = sign_that_goes(&world);
    world.load_road(road);
    world.run_for(seconds(30));
    world.stop_replication();
    for node in late {
        assert!(!world.reaches(&(*node).into(), &sign));
        world.read_replica(&(*node).into(), true);
    }
    let mut with_sign = world.first_road().clone();
    with_sign.version = 5;
    world.load_road(with_sign);
    world.run_for(seconds(10));
    (world, sign)
}

/// A command goes to the gateways of both sites. One that does not know the way speaks only for
/// itself.
#[test]
fn inv_08_a_gateway_that_does_not_know_a_sign_refuses_nothing() {
    let (mut world, sign) = sign_that_comes_back(&["b1", "b2"]);
    assert!(world.operator_command(&sign, text("FOG").unwrap()));
    world.run_for(seconds(5));
    assert_eq!(world.showing(sign.as_str()), text("FOG"));
    let refused = world.history().entries.iter().any(|entry| {
        matches!(
            &entry.event,
            Event::Alarm {
                alarm: Alarm::OverrideRefused { .. },
                ..
            }
        )
    });
    assert!(!refused);
}

/// The field processor has its session with the node of a site that knows less than the other.
#[test]
fn inv_21_a_node_hears_of_signs_that_its_neighbour_does_not_know() {
    for (late, node) in [("a1", "a2"), ("a2", "a1")] {
        let (mut world, sign) = sign_that_comes_back(&[late]);
        assert!(!world.reaches(&late.into(), &sign));
        // By hand, at the cabinet, since a command has to go through a gateway too.
        world.set_maintenance(&sign, text("FOG"));
        world.run_for(seconds(10));
        let core = world.core(&node.into()).unwrap();
        let shows = core.live().device(&sign).unwrap().output.clone();
        assert_eq!(shows, text("FOG"), "{node}");
    }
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
    // The other site gets the same road. What was seen until now shows nothing of the limits.
    world.assign_road("a", road_version(world.first_road(), 2));
    world.run_for(seconds(25));
    let same = counts(&world);
    assert!(same.changed.is_empty() && same.compared <= 3, "{same:?}");
    world.run_for(seconds(60));
    assert!(counts(&world).may_take_over(4));
    assert_eq!(check(&world.finish()), []);
}
