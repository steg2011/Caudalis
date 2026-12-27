//! Spec 043: what is wrong stands while it is so, at every node, and stays until an operator has seen it.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, fixture};
use caudalis_proto::DeviceId;
use caudalis_proto::alarm::{Alarm, Priority};
use caudalis_sim::{Endpoint, Event, LinkProfile, World, WorldConfig, check};

const SITES: [&str; 4] = ["a1", "a2", "b1", "b2"];

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn settled() -> World {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    world.run_for(seconds(60));
    for node in SITES {
        assert_eq!(keys(&world, node), Vec::<String>::new(), "{node}");
    }
    world
}

fn alarms(world: &World, node: &str) -> Vec<Alarm> {
    let core = world.core(&Endpoint::new(node)).unwrap();
    core.alarm_list().shown().into_iter().cloned().collect()
}

/// `!` before what stands, `.` before what is over. `ok` after what somebody has seen.
fn keys(world: &World, node: &str) -> Vec<String> {
    let alarms = alarms(world, node).into_iter();
    alarms
        .map(|alarm| {
            let stands = if alarm.ended_ms == 0 { "!" } else { "." };
            let seen = if alarm.acknowledged.is_some() {
                " ok"
            } else {
                ""
            };
            format!("{stands}{}{seen}", alarm.key)
        })
        .collect()
}

fn acknowledge(world: &mut World, node: &str, key: &str) -> usize {
    let key = key.to_owned();
    let seen = world.act(&Endpoint::new(node), move |core, now| {
        (core.acknowledge_alarms(now, "kim", &[key]), Vec::new())
    });
    seen.unwrap().len()
}

fn finish(world: World) {
    assert_eq!(check(&world.finish()), []);
}

/// AC1, AC2, AC4: every node has it, with its signs, and one that is over waits for somebody.
#[test]
fn inv_21_a_silent_field_processor_is_one_alarm_until_it_is_back_and_seen() {
    let mut world = settled();
    let field = world.field_names()[0].clone();
    let of_field = |world: &World| {
        let devices = world.devices().into_iter().map(|(id, _)| id);
        let on_road = |id: &DeviceId| world.first_road().signs().any(|sign| sign == id);
        let devices =
            devices.filter(|id| world.field_of(id).as_ref() == Some(&field) && on_road(id));
        devices.map(|id| id.as_str().to_owned()).collect::<Vec<_>>()
    };
    let devices = of_field(&world);
    world.stop_field(&field);
    world.run_for(seconds(16));
    let silent = format!("field_silent/{}", field.as_str());
    for node in SITES {
        assert_eq!(keys(&world, node), [format!("!{silent}")], "{node}");
        let alarm = &alarms(&world, node)[0];
        assert_eq!(alarm.device_ids, devices);
        assert_eq!(alarm.priority(), Priority::High);
    }
    world.start_field(&field);
    world.run_for(seconds(15));
    // The history has it once, however many nodes know.
    let told = world
        .history()
        .entries
        .iter()
        .filter_map(|entry| match &entry.event {
            Event::AlarmNews { news, .. } => Some(news.kind()),
            _ => None,
        });
    assert_eq!(told.collect::<Vec<_>>(), ["began", "ended"]);
    for node in SITES {
        assert_eq!(keys(&world, node), [format!(".{silent}")], "{node}");
    }
    // Seen at one node that is not even in control, so seen at all.
    let node = SITES.map(Endpoint::new);
    let standby = node.iter().find(|n| world.controller().as_ref() != Some(n));
    assert_eq!(
        acknowledge(&mut world, standby.unwrap().as_str(), &silent),
        1
    );
    world.run_for(seconds(1));
    for node in SITES {
        assert_eq!(keys(&world, node), Vec::<String>::new(), "{node}");
    }
    finish(world);
}

/// AC3: who takes control next knows what has been seen.
#[test]
fn an_acknowledgement_outlives_the_node_that_took_it() {
    let mut world = settled();
    let sign = world.devices()[0].0.clone();
    world.set_dark(&sign, true);
    world.run_for(seconds(10));
    let dark = format!("sign_dark/{sign}");
    let first = world.controller().unwrap();
    assert_eq!(keys(&world, first.as_str()), [format!("!{dark}")]);
    assert_eq!(acknowledge(&mut world, first.as_str(), &dark), 1);
    world.run_for(seconds(1));
    world.crash_node(&first);
    world.run_for(seconds(40));
    let next = world.controller().unwrap();
    assert_ne!(next, first);
    let silent = format!("!node_silent/{}", first.as_str());
    let both = [silent, format!("!{dark} ok")];
    assert_eq!(keys(&world, next.as_str()), both);
    // It comes back and has lost its memory. The others tell it.
    world.start_node(&first);
    world.run_for(seconds(40));
    assert!(keys(&world, first.as_str()).contains(&both[1]));
    // It works, and fails again: that is news.
    world.set_dark(&sign, false);
    world.run_for(seconds(15));
    world.set_dark(&sign, true);
    world.run_for(seconds(15));
    for node in SITES {
        assert!(keys(&world, node).contains(&format!("!{dark}")), "{node}");
    }
    finish(world);
}

/// AC1 for plans: it stands while a sign does not follow the plan.
#[test]
fn inv_19_a_plan_that_lacks_a_sign_is_an_alarm_with_its_place() {
    let mut world = settled();
    let node = world.controller().unwrap();
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m: 2_900,
        blocked_lanes: [1].into(),
    };
    let (id, proposal) = world.propose(&node, incident).unwrap();
    let sign: DeviceId = proposal.devices.keys().next().unwrap().clone();
    let plan = world.confirm(&node, id, true).unwrap();
    world.run_for(seconds(15));
    assert_eq!(keys(&world, node.as_str()), Vec::<String>::new());
    world.set_dark(&sign, true);
    world.run_for(seconds(15));
    let incomplete = format!("plan_incomplete/{plan}");
    for node in SITES {
        let all = alarms(&world, node);
        let alarm = all.iter().find(|alarm| alarm.key == incomplete).unwrap();
        assert_eq!(alarm.device_ids, [sign.as_str()]);
        assert_eq!(alarm.place.as_ref().unwrap().position_m, 2_900);
        assert_eq!(alarm.ended_ms, 0);
    }
    world.set_dark(&sign, false);
    world.run_for(seconds(15));
    for node in SITES {
        assert!(
            keys(&world, node).contains(&format!(".{incomplete}")),
            "{node}"
        );
    }
    finish(world);
}

/// AC1: nobody in control is the most urgent of all.
#[test]
fn inv_24_nobody_in_control_is_critical() {
    let mut world = settled();
    world.lose_lease_store(seconds(60));
    world.run_for(seconds(45));
    for node in SITES {
        let first = &alarms(&world, node)[0];
        assert_eq!(first.key, "no_control/all", "{node}");
        assert_eq!(first.priority(), Priority::Critical);
    }
    world.run_for(seconds(60));
    assert!(world.controller().is_some());
    for node in SITES {
        assert!(
            keys(&world, node).contains(&".no_control/all".to_owned()),
            "{node}"
        );
    }
}

/// Signs that find their first field processor, or another one, are no alarm of their own. Signs that none can take are.
#[test]
fn signs_on_the_network_are_an_alarm_only_if_nobody_takes_them() {
    let networked = |id: &DeviceId| !id.as_str().starts_with('l');
    let config = WorldConfig::corridor(LinkProfile::steady(20)).on_the_network(networked);
    let mut world = World::new(config, 1);
    world.run_for(seconds(120));
    assert_eq!(keys(&world, "a1"), Vec::<String>::new());
    let fields = world.field_names();
    world.stop_field(&fields[0]);
    let silent = format!("!field_silent/{}", fields[0].as_str());
    world.run_for(seconds(60));
    assert_eq!(keys(&world, "a1"), [silent.as_str()]);
    world.run_for(seconds(60));
    let moved = format!("!signs_moved/{}", fields[0].as_str());
    assert_eq!(keys(&world, "a1"), [silent.as_str(), moved.as_str()]);
    for field in &fields[1..] {
        world.stop_field(field);
    }
    world.run_for(seconds(130));
    for node in SITES {
        assert!(
            keys(&world, node).contains(&"!no_holder/all".to_owned()),
            "{node}"
        );
    }
    finish(world);
}
