//! Spec 034: a plan in force is changed, and no sign goes back to normal in between.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_control::{Changes, Incident, IncidentKind, Proposal, fixture};
use caudalis_core::Alarm;
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{PlanId, Timestamp};
use caudalis_sim::{Endpoint, Event, LinkProfile, World, WorldConfig, check};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn kmh(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

fn collision(blocked: &[u8]) -> Incident {
    Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m: 4_200,
        blocked_lanes: blocked.iter().copied().collect(),
    }
}

/// A plan for lane 3 in force, and the change that closes lane 2 as well and brings the limit of the
/// incident 1 km further back, confirmed at this moment.
fn changed(world: &mut World) -> (Proposal, PlanId, Proposal, PlanId, Timestamp) {
    world.run_for(seconds(2));
    let node = world.controller().unwrap();
    let (id, old) = world.propose(&node, collision(&[3])).unwrap();
    let before = world.confirm(&node, id, false).unwrap();
    world.run_for(seconds(15));
    let changes = Changes {
        hold_m: 1_200,
        replaces: Some(before.clone()),
        ..Changes::default()
    };
    let proposed = world.propose_changed(&node, collision(&[2, 3]), changes);
    let (id, new) = proposed.unwrap();
    let plan = world.confirm(&node, id, false).unwrap();
    let at = world.history().entries.last().unwrap().at;
    (old, before, new, plan, at)
}

/// The usual values that signs of both plans showed since then.
fn went_back(world: &World, old: &Proposal, new: &Proposal, since: Timestamp) -> Vec<String> {
    let entries = world.history().entries.iter();
    let shown = entries
        .filter(|e| e.at >= since)
        .filter_map(|e| match &e.event {
            Event::Showed { device, value, .. } => Some((device, value)),
            _ => None,
        });
    let both =
        |device: &&str| old.devices.contains_key(*device) && new.devices.contains_key(*device);
    let usual = shown.filter(|(_, value)| **value == kmh(100));
    let usual = usual.map(|(device, _)| device.as_str());
    usual.filter(both).map(str::to_owned).collect()
}

fn plans_on_the_road(world: &mut World) -> BTreeSet<PlanId> {
    let node = world.controller().unwrap();
    world.active_plans(&node).into_iter().collect()
}

/// AC5.
#[test]
fn inv_11_12_13_no_sign_goes_back_while_a_plan_is_changed() {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    let (old, before, new, plan, at) = changed(&mut world);
    world.run_for(seconds(40));
    assert_eq!(went_back(&world, &old, &new, at), Vec::<String>::new());
    for (device, proposed) in &new.devices {
        let shown = world.showing(device.as_str());
        assert_eq!(shown.as_ref(), Some(&proposed.value), "{device}");
    }
    assert_eq!(plans_on_the_road(&mut world), [plan.clone()].into());
    let replaced = Alarm::PlanReplaced { plan, before };
    let entries = &world.history().entries;
    let raised = entries.iter().filter_map(|e| match &e.event {
        Event::Alarm { alarm, .. } => Some(alarm),
        _ => None,
    });
    assert_eq!(raised.collect::<Vec<_>>(), [&replaced]);
    world.record_knowledge();
    assert_eq!(check(&world.finish()), []);
}

/// AC5: a cabinet is lost at the moment of the change. The plan before stays, and so does what the
/// other signs show of it.
#[test]
fn inv_11_19_a_lost_cabinet_leaves_the_plan_before() {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    let nodes: Vec<Endpoint> = ["a1", "a2", "b1", "b2"].map(Endpoint::new).into();
    let (old, before, new, plan, at) = changed(&mut world);
    world.set_cut(&nodes, &["fp4".into()], true);
    world.run_for(seconds(20));
    world.set_cut(&nodes, &["fp4".into()], false);
    world.run_for(seconds(40));
    assert_eq!(went_back(&world, &old, &new, at), Vec::<String>::new());
    assert_eq!(
        plans_on_the_road(&mut world),
        [before.clone(), plan.clone()].into()
    );
    let incomplete = Alarm::ChangeIncomplete {
        plan,
        before: before.clone(),
    };
    let entries = &world.history().entries;
    let told = |e: &caudalis_sim::Entry| matches!(&e.event, Event::Alarm { alarm, .. } if *alarm == incomplete);
    assert_eq!(entries.iter().filter(|e| told(e)).count(), 1);
    // The operator ends it.
    world.clear_plan(&before).unwrap();
    world.run_for(seconds(40));
    world.record_knowledge();
    assert_eq!(check(&world.finish()), []);
}

/// AC5: the node in control dies before the signs have answered.
#[test]
fn inv_11_19_the_next_holder_finds_both_plans() {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    let (old, before, new, plan, at) = changed(&mut world);
    world.run_for(Duration::from_millis(30));
    let node = world.controller().unwrap();
    world.crash_node(&node);
    world.run_for(seconds(60));
    assert_eq!(went_back(&world, &old, &new, at), Vec::<String>::new());
    assert_eq!(plans_on_the_road(&mut world), [before, plan].into());
    world.start_node(&node);
    world.run_for(seconds(30));
    world.record_knowledge();
    assert_eq!(check(&world.finish()), []);
}
