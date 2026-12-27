//! Spec 004: the event log at every node, returning nodes, bad events and planned handover.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, fixture};
use caudalis_core::{Alarm, HandoverError, ProposeError};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{EventId, PlanId};
use caudalis_sim::{
    Endpoint, Event, LinkProfile, Mix, SCENARIOS, World, WorldConfig, check, deadly_event,
    new_fields, run_scenario, run_seed_with,
};

const NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];

/// A corridor in good order, with site a in control.
fn world() -> World {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    world.run_for(seconds(2));
    if !world.holder().unwrap().as_str().starts_with('a') {
        world.hand_over("a").unwrap();
        world.run_for(seconds(1));
    }
    assert!(world.holder().unwrap().as_str().starts_with('a'));
    world
}

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

fn site(name: &str) -> Vec<Endpoint> {
    [format!("{name}1"), format!("{name}2")]
        .map(Endpoint::new)
        .to_vec()
}

fn nodes() -> Vec<Endpoint> {
    NODES.map(Endpoint::new).to_vec()
}

fn collision(id: &str, lane: u8) -> Incident {
    Incident {
        id: id.into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m: 4_200,
        blocked_lanes: [lane].into(),
    }
}

/// An operator accepts what is proposed for an incident.
fn respond(world: &mut World, id: &str) -> PlanId {
    let node = world.controller().unwrap();
    let (proposal, _) = world.propose(&node, collision(id, 3)).unwrap();
    world.confirm(&node, proposal, false).unwrap()
}

fn has(world: &World, node: &str, entity: &str) -> bool {
    let core = world.core(&node.into()).unwrap();
    core.projection().entities().0.contains(entity)
}

fn ready(world: &World, node: &str) -> bool {
    world.core(&node.into()).unwrap().replica().ready()
}

fn alarms(world: &World) -> Vec<(&str, &Alarm)> {
    let entries = world.history().entries.iter();
    let alarms = entries.filter_map(|entry| match &entry.event {
        Event::Alarm { node, alarm } => Some((node.as_str(), alarm)),
        _ => None,
    });
    alarms.collect()
}

/// Ends the run and applies every checker, those that compare the nodes included.
fn finish(mut world: World) {
    world.record_knowledge();
    assert_eq!(check(&world.finish()), []);
}

/// AC2: closed at one site while the other cannot hear it, then edited at the other.
#[test]
fn inv_22_a_closed_incident_does_not_come_back_after_a_partition() {
    let mut world = world();
    let active = world.controller().unwrap();
    world.propose(&active, collision("i1", 3)).unwrap();
    world.run_for(seconds(1));
    world.set_cut(&site("a"), &site("b"), true);
    world.close_incident(&active, &"i1".into()).unwrap();
    world.run_for(seconds(1));
    assert!(!has(&world, "a1", "incident/i1") && has(&world, "b1", "incident/i1"));
    // Now site a loses the witness too, so site b takes over.
    world.set_cut(&site("a"), &["w".into()], true);
    world.run_for(seconds(6));
    let successor = world.controller().unwrap();
    assert!(successor.as_str().starts_with('b'));
    world.propose(&successor, collision("i1", 2)).unwrap();
    world.run_for(seconds(1));
    world.set_cut(&site("a"), &[site("b"), vec!["w".into()]].concat(), false);
    world.run_for(seconds(2));
    for node in NODES {
        assert!(!has(&world, node, "incident/i1"), "{node}");
    }
    let again = world.propose(&successor, collision("i1", 2));
    assert_eq!(again, Err(ProposeError::Closed));
    world.run_for(seconds(25));
    finish(world);
}

/// AC4.
#[test]
fn inv_23_a_damaged_projection_is_repaired() {
    for at_active in [false, true] {
        let mut world = world();
        let plan = respond(&mut world, "i1");
        world.run_for(seconds(1));
        let entity = format!("plan/{plan}");
        let active = world.controller().unwrap();
        let victim = if at_active { active } else { "b2".into() };
        world.damage(&victim, &entity);
        assert!(!has(&world, victim.as_str(), &entity));
        world.run_for(seconds(15));
        assert!(has(&world, victim.as_str(), &entity));
        let drift = |(_, alarm): &(_, &Alarm)| matches!(alarm, Alarm::Drift { .. });
        assert!(alarms(&world).iter().any(drift));
        world.run_for(seconds(15));
        finish(world);
    }
}

/// AC5.
#[test]
fn inv_24_a_returning_node_catches_up_first() {
    let mut world = world();
    world.crash_node(&"b1".into());
    for n in 0..40 {
        let device = format!("s{}", n % 8 + 1);
        world.operator_command(&device.as_str().into(), kmh(50 + n % 5 * 10));
        world.run_for(Duration::from_millis(100));
    }
    world.start_node(&"b1".into());
    // It has nothing to say to an operator yet.
    let answer = world.propose(&"b1".into(), collision("i1", 3));
    assert_eq!(answer, Err(ProposeError::NotReady));
    let active = world.controller().unwrap();
    while !ready(&world, "b1") {
        world.run_for(Duration::from_millis(20));
    }
    let extent = |node: &Endpoint| world.core(node).unwrap().replica().extent().clone();
    assert!(extent(&"b1".into()).covers(&extent(&active)));
    assert!(world.propose(&"b1".into(), collision("i1", 3)).is_ok());
    world.run_for(seconds(25));
    finish(world);
}

/// AC5: there may be nobody left to ask.
#[test]
fn inv_24_a_node_alone_starts_after_ten_seconds() {
    let mut world = world();
    for node in nodes() {
        world.crash_node(&node);
    }
    world.start_node(&"a1".into());
    world.run_for(Duration::from_millis(9_500));
    assert!(!ready(&world, "a1"));
    world.run_for(seconds(1));
    assert!(ready(&world, "a1"));
}

/// AC6: every node sets the event aside and goes on with the next.
#[test]
fn inv_25_a_malformed_event_is_set_aside() {
    let mut world = world();
    world.inject(&"b2".into(), vec![0xff; 9]);
    world.run_for(seconds(2));
    let plan = respond(&mut world, "i1");
    world.run_for(seconds(1));
    let event = EventId { epoch: 0, index: 1 };
    for node in NODES {
        let replica = world.core(&node.into()).unwrap().replica();
        assert_eq!(*replica.dead_letters(), [event].into(), "{node}");
        assert!(has(&world, node, &format!("plan/{plan}")), "{node}");
        let told = |(n, alarm): &(&str, &Alarm)| {
            *n == node && matches!(alarm, Alarm::EventSetAside { event: e, .. } if *e == event)
        };
        assert_eq!(alarms(&world).into_iter().filter(told).count(), 1);
    }
    world.run_for(seconds(25));
    finish(world);
}

/// AC7: each node dies of it three times, and then never again.
#[test]
fn inv_25_an_event_that_kills_the_process() {
    let mut world = world();
    world.inject(&"b2".into(), deadly_event());
    world.run_for(seconds(20));
    let plan = respond(&mut world, "i1");
    world.crash_node(&"b1".into());
    world.start_node(&"b1".into());
    world.run_for(seconds(25));
    for node in NODES {
        let killed = |entry: &&caudalis_sim::Entry| matches!(&entry.event, Event::NodeDown { node: n, killed_by: Some(_) } if n.as_str() == node);
        let deaths = world.history().entries.iter().filter(killed).count();
        assert_eq!(deaths, 3, "{node}");
        assert!(has(&world, node, &format!("plan/{plan}")), "{node}");
    }
    finish(world);
}

/// AC7: only the release at site b has the bug, as after a standby-first upgrade. The active
/// node must not hand the event back to those it kills.
#[test]
fn inv_25_an_event_that_kills_only_the_standby() {
    let mut world = world();
    for node in site("a") {
        world.set_immune(&node);
    }
    world.inject(&"a1".into(), deadly_event());
    world.run_for(seconds(40));
    let plan = respond(&mut world, "i1");
    world.run_for(seconds(1));
    for node in NODES {
        let killed = |entry: &&caudalis_sim::Entry| matches!(&entry.event, Event::NodeDown { node: n, killed_by: Some(_) } if n.as_str() == node);
        let deaths = world.history().entries.iter().filter(killed).count();
        let expected = if node.starts_with('b') { 3 } else { 0 };
        assert_eq!(deaths, expected, "{node}");
        assert!(ready(&world, node), "{node}");
        assert!(has(&world, node, &format!("plan/{plan}")), "{node}");
    }
    let drift = |(_, alarm): &(&str, &Alarm)| matches!(alarm, Alarm::Drift { .. });
    assert!(!alarms(&world).iter().any(drift));
}

/// AC8.
#[test]
fn inv_28_a_hundred_planned_handovers() {
    let scenario = SCENARIOS
        .iter()
        .find(|s| s.name == "planned-handover")
        .unwrap();
    std::thread::scope(|scope| {
        for part in 0..4 {
            scope.spawn(move || {
                for seed in (part..100).step_by(4) {
                    let report = run_scenario(scenario, seed, None);
                    assert_eq!(report.violations, [], "seed {seed}");
                    assert!(report.interruption.unwrap() < seconds(1), "seed {seed}");
                }
            });
        }
    });
}

/// AC8, there and back, with a plan in force that nobody has to repeat.
#[test]
fn inv_28_the_new_holder_knows_everything_at_once() {
    let mut world = world();
    let plan = respond(&mut world, "i1");
    world.run_for(seconds(1));
    let first = world.controller().unwrap();
    for to in ["b", "a"] {
        world.hand_over(to).unwrap();
        world.run_for(seconds(1));
        let holder = world.controller().unwrap();
        assert!(holder.as_str().starts_with(to));
        assert!(world.active_plans(&holder).contains(&plan));
        assert!(has(&world, holder.as_str(), &format!("plan/{plan}")));
    }
    // It may stay at its own site too, on whichever node.
    world.hand_over("a").unwrap();
    world.run_for(seconds(1));
    assert!(world.controller().unwrap().as_str().starts_with('a'));
    assert!(first.as_str().starts_with('a'));
    world.run_for(seconds(25));
    assert_eq!(alarms(&world), []);
    finish(world);
}

/// AC9.
#[test]
fn inv_28_no_handover_to_a_site_that_is_gone_or_behind() {
    let mut world = world();
    let holder = world.controller();
    world.set_cut(&site("a"), &site("b"), true);
    world.run_for(seconds(2));
    assert_eq!(world.hand_over("b"), Err(HandoverError::NotReady));
    world.set_cut(&site("a"), &site("b"), false);
    world.run_for(seconds(1));
    // Reachable a moment ago, but it does not get the last event.
    world.set_cut(&site("a"), &site("b"), true);
    assert!(world.operator_command(&"s1".into(), kmh(80)));
    world.hand_over("b").unwrap();
    // Nobody commands while it hangs in the balance.
    assert!(!world.operator_command(&"s1".into(), kmh(60)));
    world.run_for(seconds(1));
    let failed = Alarm::HandoverFailed { to: "b".into() };
    assert!(alarms(&world).iter().any(|(_, alarm)| **alarm == failed));
    assert_eq!(world.controller(), holder);
    assert!(world.operator_command(&"s1".into(), kmh(60)));
    world.set_cut(&site("a"), &site("b"), false);
    world.run_for(seconds(25));
    finish(world);
}

/// AC10: the new holder has the plan from the log, and says which sign lacks its part.
#[test]
fn inv_22_the_next_site_knows_what_the_lost_site_wanted() {
    let mut world = world();
    world.set_cut(&nodes(), &["fp4".into()], true);
    let plan = respond(&mut world, "i1");
    world.run_for(seconds(1));
    for node in site("a") {
        world.crash_node(&node);
    }
    world.run_for(seconds(6));
    let holder = world.controller().unwrap();
    assert!(has(&world, holder.as_str(), &format!("plan/{plan}")));
    // Long enough for the commands to run out.
    world.run_for(seconds(6));
    world.set_cut(&nodes(), &["fp4".into()], false);
    world.run_for(seconds(20));
    let told = |(node, alarm): &(&str, &Alarm)| {
        *node == holder.as_str()
            && matches!(alarm, Alarm::NotAcknowledged { plan: p, devices }
                if *p == plan && devices.contains("s8"))
    };
    assert!(alarms(&world).iter().any(told), "{:?}", alarms(&world));
    for node in site("a") {
        world.start_node(&node);
    }
    world.run_for(seconds(25));
    finish(world);
}

/// AC10: the road decides, whatever became of the event.
#[test]
fn inv_22_the_log_follows_the_road_after_a_site_is_lost() {
    // The signs follow the plan, but its event never left the site.
    let mut world = world();
    world.set_cut(&site("a"), &site("b"), true);
    let plan = respond(&mut world, "i1");
    let entity = format!("plan/{plan}");
    world.run_for(seconds(1));
    for node in site("a") {
        world.crash_node(&node);
    }
    world.set_cut(&site("a"), &site("b"), false);
    world.run_for(seconds(6));
    let holder = world.controller().unwrap();
    assert!(!has(&world, holder.as_str(), &entity));
    assert!(world.active_plans(&holder).contains(&plan));
    world.run_for(seconds(14));
    assert!(has(&world, holder.as_str(), &entity));
    // The lost site returns with its own event for the same plan.
    for node in site("a") {
        world.start_node(&node);
    }
    world.run_for(seconds(25));
    finish(world);

    // The event was replicated, but no command reached a sign.
    let mut world = self::world();
    let fields = world.field_names();
    world.set_cut(&nodes(), &fields, true);
    let plan = respond(&mut world, "i1");
    let entity = format!("plan/{plan}");
    world.run_for(seconds(1));
    for node in site("a") {
        world.crash_node(&node);
    }
    world.run_for(seconds(12));
    world.set_cut(&nodes(), &fields, false);
    let holder = world.controller().unwrap();
    assert!(has(&world, holder.as_str(), &entity));
    world.run_for(seconds(16));
    assert!(!has(&world, holder.as_str(), &entity));
    // Not without a word.
    let told = |(node, alarm): &(&str, &Alarm)| {
        *node == holder.as_str()
            && matches!(alarm, Alarm::NotAcknowledged { plan: p, devices }
                if *p == plan && devices.len() == 14)
    };
    assert!(alarms(&world).iter().any(told), "{:?}", alarms(&world));
    for node in site("a") {
        world.start_node(&node);
    }
    world.run_for(seconds(25));
    finish(world);
}

/// AC10: what the new holder made up from the road gives way when the lost site returns, and
/// the operator learns what is missing from it.
#[test]
fn adr_0008_the_real_plan_comes_back_with_the_lost_site() {
    let mut world = world();
    world.set_dark(&"s7".into(), true);
    world.run_for(seconds(1));
    world.set_cut(&site("a"), &site("b"), true);
    world.set_cut(&nodes(), &["fp4".into()], true);
    let plan = respond(&mut world, "i1");
    let at = |world: &World, node: &str| {
        let core = world.core(&node.into()).unwrap();
        core.projection().plans()[&plan].clone()
    };
    let original = at(&world, "a1");
    world.run_for(seconds(1));
    for node in site("a") {
        world.crash_node(&node);
    }
    world.set_cut(&site("a"), &site("b"), false);
    world.run_for(seconds(10));
    world.set_cut(&nodes(), &["fp4".into()], false);
    world.run_for(seconds(20));
    assert!(at(&world, "b1").recovered);
    for node in site("a") {
        world.start_node(&node);
    }
    world.run_for(seconds(5));
    assert_eq!(at(&world, "b1"), original);
    world.set_dark(&"s7".into(), false);
    world.run_for(seconds(20));
    let lost = |sign: &str| {
        let (plan, device) = (plan.clone(), sign.into());
        Alarm::SignLost { plan, device }
    };
    let returned = Alarm::SkippedSignReturned {
        plan: plan.clone(),
        device: "s7".into(),
    };
    for expected in [lost("s8"), returned] {
        let alarms = alarms(&world);
        assert!(alarms.iter().any(|(_, a)| **a == expected), "{alarms:?}");
    }
    finish(world);
}

/// AC5: a peer whose disk takes nothing does not win the lease over nodes with everything.
#[test]
fn inv_24_a_node_that_cannot_save_does_not_take_over() {
    let mut world = world();
    let active = world.controller().unwrap();
    let peer = if active.as_str() == "a1" { "a2" } else { "a1" };
    world.set_log_disk_full(&peer.into(), true);
    let plan = respond(&mut world, "i1");
    world.run_for(seconds(4));
    world.crash_node(&active);
    world.run_for(seconds(5));
    let holder = world.controller().unwrap();
    assert!(holder.as_str().starts_with('b'), "{holder}");
    assert!(has(&world, holder.as_str(), &format!("plan/{plan}")));
    let failed = |(node, alarm): &(&str, &Alarm)| *node == peer && **alarm == Alarm::LogDiskFailed;
    assert!(alarms(&world).iter().any(failed));
    world.set_log_disk_full(&peer.into(), false);
    world.start_node(&active);
    world.run_for(seconds(25));
    finish(world);
}

/// A site is lost with an event of which the other has only heard. The other one waits its ten seconds
/// (A9), takes control and keeps it: it does not start over for what nobody can send any more.
#[test]
fn inv_24_26_a_site_goes_on_without_what_only_the_lost_site_had() {
    let mut world = world();
    for node in site("b") {
        world.set_log_disk_full(&node, true);
    }
    respond(&mut world, "i1");
    world.run_for(seconds(4));
    assert!(!ready(&world, "b1") && !ready(&world, "b2"));
    for node in site("a") {
        world.crash_node(&node);
    }
    for node in site("b") {
        world.set_log_disk_full(&node, false);
    }
    world.run_for(seconds(13));
    let holder = world.controller().expect("site b is in control");
    assert!(holder.as_str().starts_with('b'), "{holder}");
    for second in 0..30 {
        world.run_for(seconds(1));
        assert!(
            ready(&world, "b1") && ready(&world, "b2"),
            "after {second} s"
        );
        assert_eq!(world.controller(), Some(holder.clone()));
    }
    // Operators are served.
    assert!(world.propose(&holder, collision("i2", 2)).is_ok());
    for node in site("a") {
        world.start_node(&node);
    }
    world.run_for(seconds(25));
    finish(world);
}

/// AC11: the fast tier. `just sim` runs many more.
#[test]
fn inv_29_every_mix_of_releases_works_together() {
    // Playing the previous release proves something only if this one has added fields.
    assert!(!new_fields().is_empty());
    std::thread::scope(|scope| {
        for mix in Mix::ALL {
            scope.spawn(move || {
                for seed in 0..10 {
                    let report = run_seed_with(seed, Some(mix));
                    assert_eq!(report.violations, [], "{mix:?} seed {seed}");
                }
                for scenario in &SCENARIOS {
                    let report = run_scenario(scenario, 3, Some(mix));
                    assert_eq!(report.violations, [], "{mix:?} {}", scenario.name);
                }
            });
        }
    });
}
