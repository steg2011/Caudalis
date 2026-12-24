//! Response plans in the core: INV-14, INV-18, INV-19, INV-21 and INV-32.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use caudalis_control::{Conflict, fixture};
use caudalis_core::{
    Alarm, ClearError, CommandStatus, ConfirmError, DEFAULT_VALIDITY, Dispatch, PlanStatus,
};
use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, CommandAction};
use common::{Bench, Disk, PLAN_TIMEOUT, at, core, incident, up};

fn speed_on(dispatches: &[Dispatch], device: &str) -> Option<Value> {
    let command = dispatches.iter().find(|d| d.command.device_id == device);
    command?.command.value.clone()?.value
}

#[test]
fn inv_32_a_proposal_sends_nothing() {
    let mut bench = Bench::new();
    let (_, proposal) = bench.propose(incident("i1", 4_200, 3));
    assert!(!proposal.devices.is_empty());
    bench.wait(PLAN_TIMEOUT * 2);
    assert!(bench.core.commander().desk().unwrap().sent().is_empty());
    assert!(bench.core.active_plans(up(bench.now)).is_empty());
}

#[test]
fn inv_18_what_was_confirmed_is_what_is_sent() {
    let mut bench = Bench::new();
    let (id, proposal) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    // INV-19: every command at once, one per device.
    assert_eq!(sent.len(), proposal.devices.len());
    for dispatch in &sent {
        let command = &dispatch.command;
        let proposed = &proposal.devices[command.device_id.as_str()];
        assert_eq!(command.value.as_ref(), Some(&proposed.value));
        let claim = command.plan.as_ref().unwrap();
        assert_eq!(claim.plan_id, plan.as_str());
        assert_eq!(claim.priority, proposal.priority);
        assert_eq!(claim.distance_m, proposed.distance_m);
    }
    // A different road from now on. The plan in force stays as it was confirmed.
    let mut road = fixture::road();
    road.version = 2;
    road.corridors
        .get_mut(fixture::CORRIDOR)
        .unwrap()
        .normal_kmh = 60;
    bench.core.load_road(road);
    bench.obey(&sent);
    bench.wait(PLAN_TIMEOUT);
    assert_eq!(speed_on(&sent, "s6"), Some(Value::SpeedKmh(80)));
    let commands = bench.core.commander().desk().unwrap().sent();
    assert_eq!(commands.len(), sent.len());
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
    assert_eq!(bench.core.take_alarms(), []);
    // It cannot be confirmed twice.
    assert_eq!(bench.confirm(id), Err(ConfirmError::Unknown));
}

#[test]
fn a_proposal_goes_out_of_date() {
    // Another plan.
    let mut bench = Bench::new();
    let (first, _) = bench.propose(incident("i1", 4_200, 3));
    let (second, _) = bench.propose(incident("i2", 1_200, 3));
    let (_, sent) = bench.confirm(first).unwrap();
    assert_eq!(bench.confirm(second), Err(ConfirmError::Outdated));
    bench.obey(&sent);
    assert_eq!(bench.confirm(second), Err(ConfirmError::Outdated));

    // Another road model.
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let mut road = fixture::road();
    road.version = 2;
    bench.core.load_road(road);
    assert_eq!(bench.confirm(id), Err(ConfirmError::Outdated));

    // A sign it uses has failed. One it does not use does not matter.
    for (sign, expected) in [("s8", Some(ConfirmError::Outdated)), ("s1", None)] {
        let mut bench = Bench::new();
        let (id, _) = bench.propose(incident("i1", 4_200, 3));
        bench.road.faulty.insert(sign.into());
        bench.report();
        assert_eq!(bench.confirm(id).err(), expected);
    }

    // A newer proposal for the same incident.
    let mut bench = Bench::new();
    let (old, _) = bench.propose(incident("i1", 4_200, 3));
    let (new, _) = bench.propose(incident("i1", 4_200, 2));
    assert_eq!(bench.confirm(old), Err(ConfirmError::Unknown));
    assert!(bench.confirm(new).is_ok());
}

#[test]
fn conflicts_need_an_explicit_yes() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 1));
    let (_, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    let (id, _) = bench.propose(incident("i2", 4_300, 2));
    let Err(ConfirmError::Conflicts(conflicts)) = bench.confirm(id) else {
        panic!("expected conflicts");
    };
    assert!(matches!(conflicts[..], [Conflict::OpposingArrows(_)]));
    assert!(bench.core.confirm(at(bench.now), id, true).is_ok());
}

#[test]
fn inv_19_the_alarm_names_the_signs_that_are_missing() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    let (answer, silent) = sent.split_at(sent.len() - 2);
    bench.obey(answer);
    bench.wait(PLAN_TIMEOUT - 1);
    assert_eq!(bench.core.take_alarms(), []);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Sending));
    bench.wait(1);
    let devices: BTreeSet<DeviceId> = silent
        .iter()
        .map(|d| DeviceId::new(&d.command.device_id))
        .collect();
    let alarm = Alarm::NotAcknowledged {
        plan: plan.clone(),
        devices: devices.clone(),
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    // Once is enough. When the commands expire the plan is known to be partial.
    bench.wait(DEFAULT_VALIDITY.as_millis() as u64);
    assert_eq!(bench.core.take_alarms(), []);
    let partial = PlanStatus::PartiallyApplied(devices);
    assert_eq!(bench.core.plan_status(&plan), Some(partial));
    // A late answer still counts.
    bench.obey(silent);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
}

#[test]
fn inv_14_a_rejection_is_reported_against_the_plan() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    let (rejected, others) = sent.split_first().unwrap();
    let ack = rejected
        .command
        .ack(AckResult::ControllerRejected, "blocked");
    bench.core.on_ack(&ack);
    bench.core.on_ack(&ack);
    let device = DeviceId::new(&rejected.command.device_id);
    let partial = PlanStatus::PartiallyApplied([device.clone()].into());
    assert_eq!(bench.core.plan_status(&plan), Some(partial.clone()));
    let alarm = Alarm::Rejected {
        plan: plan.clone(),
        device,
        reason: "ControllerRejected: blocked".into(),
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    bench.obey(others);
    assert_eq!(bench.core.plan_status(&plan), Some(partial));
}

#[test]
fn inv_21_another_node_learns_the_plans_from_reports_and_can_clear_them() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);

    // The node dies. Another starts with nothing but the lease store.
    bench.core = core("a2", 200, Disk::default());
    bench.now += 10_000;
    bench.wait(5);
    assert!(bench.core.active_plans(up(bench.now)).is_empty());
    let clear = bench.core.clear(at(bench.now), &plan);
    assert_eq!(clear, Err(ClearError::Unknown));
    bench.report();
    let active = bench.core.active_plans(up(bench.now));
    assert_eq!(active[&plan].len(), sent.len());

    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(releases.len(), sent.len());
    let releases_only = |d: &Dispatch| d.command.action() == CommandAction::Release;
    assert!(releases.iter().all(releases_only));
    // In force until the signs say otherwise.
    assert_eq!(bench.core.active_plans(up(bench.now)).len(), 1);
    bench.obey(&releases);
    assert!(bench.core.active_plans(up(bench.now)).is_empty());
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
}

#[test]
fn an_alarm_when_a_sign_comes_back_that_the_plan_was_computed_around() {
    let mut bench = Bench::new();
    bench.road.faulty.insert("s7".into());
    bench.report();
    let (id, proposal) = bench.propose(incident("i1", 4_200, 3));
    assert_eq!(proposal.skipped, ["s7".into()].into());
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    bench.wait(10);
    assert_eq!(bench.core.take_alarms(), []);
    bench.road.faulty.clear();
    bench.report();
    bench.wait(10);
    let device = "s7".into();
    let alarm = Alarm::SkippedSignReturned { plan, device };
    assert_eq!(bench.core.take_alarms(), [alarm]);
}

#[test]
fn inv_02_19_losing_control_ends_the_wait_for_answers() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (later, _) = bench.propose(incident("i2", 1_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    // The node is cut off for longer than its lease, and not told until afterwards.
    bench.now += 2_500;
    let refused = Err(ConfirmError::NotInControl(caudalis_core::NotInControl));
    assert_eq!(bench.confirm(later), refused);
    let clear = bench.core.clear(at(bench.now), &plan);
    assert!(matches!(clear, Err(ClearError::NotInControl(_))));
    bench.wait(5);
    let devices = sent
        .iter()
        .map(|d| DeviceId::new(&d.command.device_id))
        .collect();
    let alarm = Alarm::NotAcknowledged { plan, devices };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    let sent = bench.core.commander().desk().unwrap().sent();
    let pending = |s: &CommandStatus| matches!(s, CommandStatus::Pending { .. });
    assert!(!sent.values().any(pending));
}
