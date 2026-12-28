//! Spec 003: slots, claims and response plans, from the operator to the signs.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, PlanEvent, PlanState, Proposal, fixture, step};
use caudalis_core::{Alarm, PlanStatus};
use caudalis_fp_agent::{Claim, Slots};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, PlanId};
use caudalis_sim::{Endpoint, Entry, Event, LinkProfile, World, WorldConfig, check};
use proptest::prelude::*;

const NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

fn blank() -> OutputValue {
    OutputValue::blank()
}

/// The fixture road, with a node in control that has heard from every sign.
fn corridor() -> World {
    corridor_with(|_| {})
}

fn corridor_with(change: impl FnOnce(&mut WorldConfig)) -> World {
    let mut config = WorldConfig::corridor(LinkProfile::steady(20));
    change(&mut config);
    let mut world = World::new(config, 1);
    world.run_for(seconds(2));
    world
}

fn collision(id: &str, position_m: u32, lane: u8) -> Incident {
    Incident {
        id: id.into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: [lane].into(),
    }
}

/// A collision in lane 3 between gantries 8 and 9, and the plan for it confirmed.
fn respond(world: &mut World) -> (Proposal, PlanId) {
    let node = world.controller().unwrap();
    let (id, proposal) = world.propose(&node, collision("i1", 4_200, 3)).unwrap();
    let plan = world.confirm(&node, id, false).unwrap();
    (proposal, plan)
}

fn shows_plan(world: &World, proposal: &Proposal) -> bool {
    let mut devices = proposal.devices.iter();
    devices.all(|(d, p)| world.showing(d.as_str()).as_ref() == Some(&p.value))
}

fn all_nodes() -> Vec<Endpoint> {
    NODES.map(Endpoint::new).into()
}

fn issued(world: &World) -> Vec<&Entry> {
    let entries = world.history().entries.iter();
    entries
        .filter(|e| matches!(e.event, Event::Issued { .. }))
        .collect()
}

fn alarms(world: &World) -> Vec<Alarm> {
    let entries = world.history().entries.iter();
    let alarms = entries.filter_map(|e| match &e.event {
        Event::Alarm { alarm, .. } => Some(alarm.clone()),
        _ => None,
    });
    alarms.collect()
}

fn status(world: &World, plan: &PlanId) -> Option<PlanStatus> {
    world.core(&world.controller()?)?.plan_status(plan)
}

/// AC12: an incident detector tells every node. Nothing moves until somebody confirms.
#[test]
fn inv_32_a_detection_alone_sends_nothing() {
    let mut world = corridor();
    for node in all_nodes() {
        assert!(world.propose(&node, collision("i1", 4_200, 3)).is_ok());
    }
    world.run_for(seconds(30));
    assert_eq!(issued(&world).len(), 0);
    let (proposal, _) = respond(&mut world);
    world.run_for(seconds(1));
    assert!(shows_plan(&world, &proposal));
    // Changes are reported at once, not with the next snapshot.
    world.record_knowledge();
    assert_eq!(check(&world.finish()), []);
}

/// AC10, AC11: one dispatch, of the values that were confirmed, whatever happens to the road
/// model afterwards.
#[test]
fn inv_18_19_a_plan_leaves_at_once_and_is_never_recomputed() {
    let mut world = corridor();
    let (proposal, plan) = respond(&mut world);
    let mut road = fixture::road();
    road.version = 2;
    for corridor in road.corridors.values_mut() {
        corridor.normal_kmh = 60;
    }
    world.load_road(road);
    world.run_for(seconds(20));
    let sent = issued(&world);
    assert_eq!(sent.len(), proposal.devices.len());
    assert!(sent.iter().all(|e| e.at == sent[0].at));
    for entry in &sent {
        if let Event::Issued { command, .. } = &entry.event {
            let proposed = &proposal.devices[command.device_id.as_str()];
            assert_eq!(command.value.as_ref(), Some(&proposed.value));
        }
    }
    assert!(shows_plan(&world, &proposal));
    assert_eq!(status(&world, &plan), Some(PlanStatus::Applied));
    assert_eq!(alarms(&world), []);

    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(1));
    for (device, _) in proposal.devices {
        let shown = world.showing(device.as_str());
        let defaults = [kmh(100), Value::Text(String::new()).into()];
        assert!(defaults.contains(&shown.unwrap()), "{device}");
    }
    assert_eq!(check(&world.finish()), []);
}

/// AC11: one cabinet hears nothing, and the replies of another come too late.
#[test]
fn inv_19_the_alarm_names_every_sign_that_has_not_confirmed() {
    let mut world = corridor();
    let node = world.controller().unwrap();
    let (id, proposal) = world.propose(&node, collision("i1", 4_200, 3)).unwrap();
    // fp4 has gantries 7 and 8, fp3 has 5 and 6.
    world.set_cut(&all_nodes(), &["fp4".into()], true);
    for node in all_nodes() {
        let slow = LinkProfile::steady(2_800);
        world.net.set_link(&node, &"fp3".into(), slow);
    }
    let confirmed_at = world.history().entries.last().unwrap().at;
    let plan = world.confirm(&node, id, false).unwrap();
    world.run_for(seconds(20));
    let on = |gantries: [&str; 2]| {
        let devices = proposal.devices.keys();
        let at = |d: &&DeviceId| gantries.contains(&&d.as_str()[1..2]);
        devices.filter(at).cloned().collect::<BTreeSet<_>>()
    };
    let silent = on(["7", "8"]);
    let missing: BTreeSet<_> = silent.union(&on(["5", "6"])).cloned().collect();
    assert_eq!(silent.len() + 5, missing.len());
    let alarm = Alarm::NotAcknowledged {
        plan: plan.clone(),
        devices: missing,
    };
    assert_eq!(alarms(&world), [alarm]);
    let entries = &world.history().entries;
    let raised = entries
        .iter()
        .find(|e| matches!(e.event, Event::Alarm { .. }));
    let waited = raised.unwrap().at.since(confirmed_at);
    assert!((seconds(5)..seconds(6)).contains(&waited), "{waited:?}");
    // The slow ones got there. The others never will.
    let partial = PlanStatus::PartiallyApplied(silent);
    assert_eq!(status(&world, &plan), Some(partial));
}

/// AC6: a sign controller blocks a frame.
#[test]
fn inv_14_a_blocked_frame_is_reported_against_the_plan() {
    let mut world = corridor();
    world.block_sign(&"s7".into(), true);
    let (proposal, plan) = respond(&mut world);
    world.run_for(seconds(6));
    let raised = alarms(&world);
    let [
        Alarm::Rejected {
            plan: against,
            device,
            reason,
        },
        Alarm::NotAcknowledged { devices, .. },
    ] = raised.as_slice()
    else {
        panic!("{raised:?}");
    };
    assert_eq!((against, device.as_str()), (&plan, "s7"));
    assert!(reason.contains("permissive"), "{reason}");
    let only: BTreeSet<DeviceId> = ["s7".into()].into();
    assert_eq!(devices, &only);
    let partial = PlanStatus::PartiallyApplied(only);
    assert_eq!(status(&world, &plan), Some(partial));
    assert_eq!(world.showing("s7"), Some(kmh(100)));
    assert_eq!(
        world.showing("s8"),
        Some(proposal.devices["s8"].value.clone())
    );
    assert_eq!(check(&world.finish()), []);
}

/// AC7: every agent restarts, one of them while the plan is still arriving.
#[test]
fn inv_15_a_restart_in_the_middle_of_a_plan() {
    let mut world = corridor();
    world.crash_field_on_next_command(&"fp4".into(), seconds(1));
    let (first, plan) = respond(&mut world);
    world.run_for(seconds(5));
    // Whatever fp4 had saved when it crashed is there. The operator sends the rest again.
    let node = world.controller().unwrap();
    let (id, again) = world.propose(&node, collision("i2", 4_200, 3)).unwrap();
    world.confirm(&node, id, true).unwrap();
    world.run_for(seconds(1));
    assert!(shows_plan(&world, &again));

    let count = |world: &World| {
        let entries = world.history().entries.iter();
        entries
            .filter(|e| matches!(e.event, Event::Showed { .. }))
            .count()
    };
    let before = count(&world);
    for field in world.field_names() {
        world.stop_field(&field);
        world.run_for(seconds(1));
        world.start_field(&field);
    }
    world.run_for(seconds(5));
    assert_eq!(count(&world), before);
    // The claims are separate still: removing one plan leaves the other.
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(1));
    assert!(shows_plan(&world, &again));
    assert_eq!(first.devices.len(), again.devices.len());
    assert_eq!(check(&world.finish()), []);
}

/// AC8: both sites gone. The simulator's timeouts are 20 s and 60 s.
#[test]
fn inv_16_both_sites_unreachable() {
    // Shorter than the other hold, so that the fallback is seen.
    let mut world = corridor_with(|config| config.algorithm_timeout = seconds(20));
    world.algorithm_command(&"s1".into(), Some(kmh(70)));
    world.operator_command(&"s2".into(), kmh(50));
    let (proposal, _) = respond(&mut world);
    world.run_for(seconds(1));
    world.set_cut(&all_nodes(), &world.field_names(), true);
    world.run_for(seconds(19));
    assert_eq!(world.showing("s1"), Some(kmh(70)));
    // The sessions take 2 s to be given up.
    world.run_for(seconds(4));
    assert_eq!(world.showing("s1"), Some(kmh(90)));
    world.run_for(seconds(36));
    assert_eq!(world.showing("s2"), Some(kmh(50)));
    assert!(shows_plan(&world, &proposal));
    world.run_for(seconds(4));
    for sign in ["s1", "s2", "s6", "s7", "s8"] {
        assert_eq!(world.showing(sign), Some(blank()), "{sign}");
    }
    // The centre is told when it is back.
    world.set_cut(&all_nodes(), &world.field_names(), false);
    world.run_for(seconds(8));
    for sign in ["s1", "s2", "s6", "s7", "s8"] {
        assert_eq!(world.showing(sign), Some(kmh(100)), "{sign}");
    }
    let node = world.controller().unwrap();
    assert_eq!(world.active_plans(&node), []);
    world.record_knowledge();
    assert_eq!(check(&world.finish()), []);
}

/// Spec 020, AC3: with the defaults (ADR 0016).
#[test]
fn inv_16_33_everything_is_held_for_a_minute() {
    let mut world = corridor();
    world.algorithm_command(&"s1".into(), Some(kmh(70)));
    world.operator_command(&"s2".into(), kmh(50));
    let (proposal, _) = respond(&mut world);
    world.run_for(seconds(1));
    world.set_cut(&all_nodes(), &world.field_names(), true);
    world.run_for(seconds(60));
    assert_eq!(world.showing("s1"), Some(kmh(70)));
    assert_eq!(world.showing("s2"), Some(kmh(50)));
    assert!(shows_plan(&world, &proposal));
    // The sessions take 2 s to be given up.
    world.run_for(seconds(3));
    for sign in ["s1", "s2", "s6", "s7", "s8"] {
        assert_eq!(world.showing(sign), Some(blank()), "{sign}");
    }
    assert_eq!(check(&world.finish()), []);
}

/// Spec 015, AC1: the program of every field processor stops again and again meanwhile.
#[test]
fn inv_15_16_restarts_do_not_stop_the_clock() {
    // How long each run lasts, and how many there are before the sites are back.
    for (run, back_after) in [
        (3, None),
        (8, None),
        (15, None),
        (3, Some(9)),
        (15, Some(3)),
    ] {
        let mut world = corridor();
        world.operator_command(&"s2".into(), kmh(50));
        world.run_for(seconds(1));
        world.set_cut(&all_nodes(), &world.field_names(), true);
        let mut runs = 0;
        while world.showing("s2") == Some(kmh(50)) && Some(runs) != back_after {
            assert!(runs * run < 140, "still held after {runs} runs of {run} s");
            for field in world.field_names() {
                world.stop_field(&field);
            }
            world.run_for(seconds(1));
            for field in world.field_names() {
                world.start_field(&field);
            }
            world.run_for(seconds(run));
            runs += 1;
        }
        assert_eq!(Some(runs) == back_after, back_after.is_some());
        world.set_cut(&all_nodes(), &world.field_names(), false);
        world.run_for(seconds(70));
        let expected = if back_after.is_some() { 50 } else { 100 };
        assert_eq!(world.showing("s2"), Some(kmh(expected)));
        assert_eq!(check(&world.finish()), []);
    }
}

/// AC13: every node of the active site is lost, and with them all memory of the plan.
#[test]
fn inv_21_the_next_holder_knows_the_plan_from_the_road() {
    let mut world = corridor();
    let (proposal, plan) = respond(&mut world);
    world.run_for(seconds(1));
    let holder = world.controller().unwrap();
    let site = &holder.as_str()[..1];
    for node in NODES.iter().filter(|n| n.starts_with(site)) {
        world.crash_node(&(*node).into());
    }
    world.run_for(seconds(8));
    for node in NODES.iter().filter(|n| n.starts_with(site)) {
        world.start_node(&(*node).into());
    }
    world.run_for(seconds(8));
    // The nodes that have just started know it too.
    for node in all_nodes() {
        assert_eq!(
            world.active_plans(&node),
            std::slice::from_ref(&plan),
            "{node}"
        );
    }
    world.record_knowledge();
    assert_ne!(world.controller(), Some(holder));
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(1));
    assert_eq!(world.showing("s8"), Some(kmh(100)));
    assert_eq!(status(&world, &plan), Some(PlanStatus::Applied));
    assert_ne!(proposal.devices.len(), 0);
    assert_eq!(check(&world.finish()), []);
}

/// AC15: somebody at the cabinet has the sign. The centre sees it and plans around it.
#[test]
fn local_maintenance_outranks_the_centre() {
    let mut world = corridor();
    world.set_maintenance(&"s7".into(), Some(kmh(30)));
    world.operator_command(&"s7".into(), kmh(120));
    world.run_for(seconds(1));
    assert_eq!(world.showing("s7"), Some(kmh(30)));
    let node = world.controller().unwrap();
    let live = world.core(&node).unwrap().live();
    let slots = live.device(&"s7".into()).unwrap().slots.clone().unwrap();
    assert_eq!(slots.local_maintenance, Some(kmh(30)));
    assert_eq!(slots.operator, Some(kmh(120)));
    let (proposal, plan) = respond(&mut world);
    assert_eq!(proposal.skipped, ["s7".into()].into());
    assert_eq!(proposal.devices["s6"].value, kmh(60));
    world.run_for(seconds(1));
    assert_eq!(alarms(&world), []);
    world.set_maintenance(&"s7".into(), None);
    world.run_for(seconds(1));
    assert_eq!(world.showing("s7"), Some(kmh(120)));
    let device = "s7".into();
    let returned = Alarm::SkippedSignReturned { plan, device };
    assert_eq!(alarms(&world), [returned]);
    assert_eq!(check(&world.finish()), []);
}

proptest! {
    /// AC5: the planner's own claims, combined by the field processor's own rules. Plans come
    /// and go in any order.
    #[test]
    fn inv_13_overlapping_plans_never_drop_the_limit_too_fast(
        incidents in prop::collection::vec((0..4u8, 0..6_000u32, any::<bool>()), 1..8),
    ) {
        let kinds = [
            IncidentKind::Collision,
            IncidentKind::Breakdown,
            IncidentKind::Roadworks,
            IncidentKind::Congestion,
        ];
        let mut state = PlanState { road: fixture::road(), ..PlanState::default() };
        let corridor = state.road.corridors[fixture::CORRIDOR].clone();
        let mut signs: BTreeMap<DeviceId, Slots> = BTreeMap::new();
        for (n, (kind, position_m, _)) in incidents.iter().enumerate() {
            let incident = Incident {
                kind: kinds[usize::from(*kind)],
                ..collision("i", *position_m, 1)
            };
            let (next, proposals) = step(state, PlanEvent::Incident(incident));
            state = next;
            for (device, proposed) in &proposals[0].devices {
                let claim = Claim {
                    value: proposed.value.clone(),
                    priority: proposals[0].priority,
                    distance_m: proposed.distance_m,
                };
                let slots = signs.entry(device.clone()).or_default();
                slots.plans.insert(PlanId::new(n.to_string()), claim);
            }
        }
        let limits = |signs: &BTreeMap<DeviceId, Slots>| -> Vec<u32> {
            let speeds = corridor.gantries.iter().filter_map(|g| g.speed.first());
            let limit = |sign| match signs.get(sign).and_then(Slots::resolve).and_then(|v| v.value) {
                Some(Value::SpeedKmh(kmh)) => kmh,
                _ => corridor.normal_kmh,
            };
            speeds.map(limit).collect()
        };
        // All of them, then without each one that is cleared.
        for n in 0..=incidents.len() {
            for pair in limits(&signs).windows(2) {
                prop_assert!(pair[0] <= pair[1] + corridor.max_step_kmh, "{:?}", limits(&signs));
            }
            if incidents.get(n).is_some_and(|(.., cleared)| *cleared) {
                for slots in signs.values_mut() {
                    slots.plans.remove(n.to_string().as_str());
                }
            }
        }
    }
}

/// ADR 0007: a cabinet that nobody can reach gives its claims up (INV-16), and the taper
/// has a hole.
#[test]
fn inv_13_19_an_alarm_when_a_cabinet_has_dropped_its_part_of_a_plan() {
    let mut world = corridor();
    let node = world.controller().unwrap();
    let (id, _) = world.propose(&node, collision("i1", 4_700, 3)).unwrap();
    let plan = world.confirm(&node, id, false).unwrap();
    world.run_for(seconds(1));
    world.set_cut(&all_nodes(), &["fp4".into()], true);
    world.run_for(seconds(65));
    world.set_cut(&all_nodes(), &["fp4".into()], false);
    world.run_for(seconds(20));
    // Blank until an operator has decided (INV-33).
    assert_eq!(world.showing("s8"), Some(OutputValue::blank()));
    let lost = |alarm: &Alarm| matches!(alarm, Alarm::SignLost { plan: p, device } if *p == plan && *device == "s8".into());
    assert!(alarms(&world).iter().any(lost), "{:?}", alarms(&world));
    assert!(matches!(
        status(&world, &plan),
        Some(PlanStatus::PartiallyApplied(_))
    ));
    assert_eq!(check(world.history()), []);
}

#[test]
fn inv_14_a_plan_hidden_by_an_operator_and_then_refused() {
    let mut world = corridor();
    world.operator_command(&"s7".into(), kmh(50));
    world.run_for(seconds(1));
    world.block_sign(&"s7".into(), true);
    let (_, plan) = respond(&mut world);
    world.run_for(seconds(5));
    assert_eq!(alarms(&world), []);
    world.operator_release(&"s7".into());
    world.run_for(seconds(20));
    assert_eq!(world.showing("s7"), Some(kmh(50)));
    let alarms = alarms(&world);
    let expected = |alarm: &Alarm| matches!(alarm, Alarm::Rejected { plan: p, device, .. } if *p == plan && *device == "s7".into());
    assert!(
        matches!(&alarms[..], [alarm] if expected(alarm)),
        "{alarms:?}"
    );
    assert_eq!(check(world.history()), []);
}

/// What a sign has shown since a moment, from the value it showed then.
fn shown_since(world: &World, sign: &str, from: usize) -> Vec<OutputValue> {
    let entries = world.history().entries[from..].iter();
    let shown = entries.filter_map(|entry| match &entry.event {
        Event::Showed { device, value, .. } if device.as_str() == sign => Some(value.clone()),
        _ => None,
    });
    shown.collect()
}

/// ADR 0013, case 1: a sign that is dark, or that nobody can reach, when a plan is made for the
/// signs around it.
#[test]
fn inv_13_33_a_skipped_sign_that_returns_is_blank_until_the_plan_ends() {
    for unreachable in [false, true] {
        let mut world = corridor();
        let field = "fp4".into();
        if unreachable {
            world.set_cut(&all_nodes(), &[field], true);
            world.run_for(seconds(15));
        } else {
            world.set_dark(&"s7".into(), true);
            world.run_for(seconds(2));
        }
        let (proposal, plan) = respond(&mut world);
        assert!(proposal.skipped.contains("s7"));
        world.run_for(seconds(2));
        let from = world.history().entries.len();
        world.set_dark(&"s7".into(), false);
        world.mend_links();
        world.set_cut(&all_nodes(), &world.field_names(), false);
        world.run_for(seconds(30));
        assert_eq!(world.showing("s7"), Some(blank()));
        assert!(!shown_since(&world, "s7", from).contains(&kmh(100)));
        // The operator is told, and can have a plan made that uses it.
        let returned = |alarm: &Alarm| matches!(alarm, Alarm::SkippedSignReturned { device, .. } if device.as_str() == "s7");
        assert_eq!(alarms(&world).iter().filter(|a| returned(a)).count(), 1);
        let node = world.controller().unwrap();
        let again = collision("i1", 4_200, 3);
        let (id, second) = world.propose(&node, again).unwrap();
        assert!(second.devices.contains_key("s7"));
        let second_plan = world.confirm(&node, id, true).unwrap();
        world.run_for(seconds(1));
        assert_eq!(
            world.showing("s7"),
            Some(second.devices["s7"].value.clone())
        );
        world.clear_plan(&plan).unwrap();
        world.clear_plan(&second_plan).unwrap();
        world.run_for(seconds(1));
        assert_eq!(world.showing("s7"), Some(kmh(100)));
        world.run_for(seconds(25));
        world.record_knowledge();
        assert_eq!(check(&world.finish()), []);
    }
}

/// ADR 0013, case 2, for one cabinet of several. The others still follow the plan, so the signs of
/// this one stay blank.
#[test]
fn inv_16_33_a_cabinet_that_was_alone_for_too_long_is_blank_until_the_plan_ends() {
    let mut world = corridor();
    let (_, plan) = respond(&mut world);
    world.run_for(seconds(15));
    let from = world.history().entries.len();
    world.set_cut(&all_nodes(), &["fp4".into()], true);
    world.run_for(seconds(70));
    assert_eq!(shown_since(&world, "s7", from), [blank()]);
    world.set_cut(&all_nodes(), &["fp4".into()], false);
    world.run_for(seconds(30));
    assert_eq!(shown_since(&world, "s7", from), [blank()]);
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(1));
    assert_eq!(world.showing("s7"), Some(kmh(100)));
    world.run_for(seconds(25));
    assert_eq!(check(&world.finish()), []);
}

/// Spec 047: a plan is ended while a cabinet is off or out of reach, for less time than it holds on to what it was told. It
/// still has its part when it is back.
#[test]
fn inv_10_12_a_cabinet_that_missed_the_end_of_a_plan_is_told_again() {
    for (off, takeover) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut world = corridor();
        let field = Endpoint::new("fp4");
        let (proposal, plan) = respond(&mut world);
        world.run_for(seconds(2));
        assert!(shows_plan(&world, &proposal));
        if off {
            world.stop_field(&field);
        } else {
            world.set_cut(&all_nodes(), std::slice::from_ref(&field), true);
        }
        world.run_for(seconds(1));
        world.clear_plan(&plan).unwrap();
        world.run_for(seconds(15));
        if takeover {
            let holder = world.controller().unwrap();
            world.crash_node(&holder);
            world.run_for(seconds(10));
            assert_ne!(world.controller(), Some(holder));
        }
        // What it was told before is what it shows, and nobody can know better yet (INV-15).
        assert_eq!(world.showing("s8"), Some(kmh(40)));
        let from = world.history().entries.len();
        if off {
            world.start_field(&field);
        } else {
            world.set_cut(&all_nodes(), &[field], false);
        }
        world.run_for(seconds(30));
        for sign in ["s7", "s8"] {
            assert_eq!(
                world.showing(sign),
                Some(kmh(100)),
                "{sign} {off} {takeover}"
            );
        }
        let node = world.controller().unwrap();
        assert_eq!(world.active_plans(&node), []);
        // Each is told once, and nobody else is.
        let told = world.history().entries[from..].iter();
        let told = told.filter_map(|entry| match &entry.event {
            Event::Issued { command, .. } => Some(command.device_id.as_str()),
            _ => None,
        });
        let mut told: Vec<_> = told.collect();
        told.sort_unstable();
        let of_it = |device: &&str| world.field_of(&DeviceId::new(*device)) == Some("fp4".into());
        assert!(told.iter().all(of_it), "{told:?}");
        let once: BTreeSet<_> = told.iter().collect();
        assert_eq!(once.len(), told.len(), "{told:?}");
        assert_eq!(check(&world.finish()), []);
    }
}

/// ADR 0013, case 3.
#[test]
fn inv_33_new_cabinets_are_blank_until_a_site_is_in_control() {
    let mut config = WorldConfig::corridor(LinkProfile::steady(20));
    config.new_cabinets = true;
    let mut world = World::new(config, 1);
    world.set_cut(&all_nodes(), &world.field_names(), true);
    world.run_for(seconds(30));
    let signs: Vec<_> = world
        .devices()
        .into_iter()
        .map(|(device, _)| device)
        .collect();
    let blanks = |world: &World| {
        let shown = signs.iter().map(|sign| world.showing(sign.as_str()));
        shown.filter(|shown| *shown == Some(blank())).count()
    };
    assert_eq!(blanks(&world), signs.len());
    world.set_cut(&all_nodes(), &world.field_names(), false);
    world.run_for(seconds(20));
    assert_eq!(blanks(&world), 0);
    world.run_for(seconds(20));
    assert_eq!(check(&world.finish()), []);
}
