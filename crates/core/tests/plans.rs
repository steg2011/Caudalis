//! Response plans in the core: INV-14, INV-18, INV-19, INV-21 and INV-32.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use caudalis_control::{Conflict, Proposal, fixture};
use caudalis_core::{
    Alarm, ClearError, CommandStatus, ConfirmError, DEFAULT_VALIDITY, Dispatch, PlanStatus,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, CommandAction, Refusal};
use caudalis_proto::{DeviceId, PlanId};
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

/// Spec 019, A13: a sign that a plan in force skipped is blank, and does not show its normal limit.
#[test]
fn inv_13_33_a_plan_lights_a_blank_sign_where_its_taper_ends() {
    let mut bench = Bench::new();
    let gantry = ["s5", "l5-1", "l5-2", "l5-3"].map(DeviceId::new);
    bench.road.faulty.extend(gantry);
    bench.report();
    let (id, first) = bench.propose(incident("i1", 2_600, 3));
    assert!(first.skipped.contains("s5"));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    bench.road.faulty.clear();
    bench.report();
    // The taper before gantry 8 ends at s5, where the limit is back to normal.
    let speeds = |proposal: &Proposal| -> Vec<_> {
        let speeds = proposal.devices.iter();
        let speeds = speeds.filter(|(id, _)| id.as_str().starts_with('s'));
        let speeds = speeds.map(|(id, p)| (id.as_str().to_owned(), p.value.value.clone()));
        speeds.collect()
    };
    let kmh = |sign: &str, kmh| (sign.to_owned(), Some(Value::SpeedKmh(kmh)));
    let usual = [kmh("s6", 80), kmh("s7", 60), kmh("s8", 40)];
    let (id, second) = bench.propose(incident("i2", 4_200, 3));
    assert_eq!(speeds(&second), [&[kmh("s5", 100)][..], &usual].concat());
    // Once the first plan is over, the sign is no longer blank and the proposal out of date.
    let sent = bench.core.clear(at(bench.now), &plan).unwrap();
    bench.obey(&sent);
    assert_eq!(bench.confirm(id), Err(ConfirmError::Outdated));
    let (_, second) = bench.propose(incident("i2", 4_200, 3));
    assert_eq!(speeds(&second), usual);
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
    bench.wait(DEFAULT_VALIDITY.as_millis() as u64 / 2);
    bench.report();
    bench.wait(DEFAULT_VALIDITY.as_millis() as u64 / 2);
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
    bench.core.on_ack(up(bench.now), &ack);
    bench.core.on_ack(up(bench.now), &ack);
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
    bench.wait(200);
    assert_eq!(bench.core.take_alarms(), []);
    bench.road.faulty.clear();
    bench.report();
    bench.wait(200);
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
    let alarm = Alarm::NotAcknowledged {
        plan: plan.clone(),
        devices,
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    let sent = bench.core.commander().desk().unwrap().sent();
    let pending = |s: &CommandStatus| matches!(s, CommandStatus::Pending { .. });
    assert!(!sent.values().any(pending));
    // The plan is no longer this node's to follow up.
    assert_eq!(bench.core.plan_status(&plan), None);
}

/// A new node has taken over from the one that confirmed the plan. It has heard from every
/// device that `heard` accepts.
fn take_over(bench: &mut Bench, heard: impl Fn(&str) -> bool) {
    bench.core = core("a2", 200, Disk::default());
    bench.now += 10_000;
    bench.wait(5);
    let mut report = bench.road.report();
    report.devices.retain(|d| heard(&d.device_id));
    bench.core.on_report(up(bench.now), &report);
}

/// A plan in force, with every sign following it.
fn in_force(bench: &mut Bench) -> (PlanId, Vec<Dispatch>) {
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    bench.wait(PLAN_TIMEOUT);
    assert_eq!(bench.core.take_alarms(), []);
    (plan, sent)
}

/// ADR 0007: a sign may fail after it has confirmed.
#[test]
fn inv_13_14_an_alarm_when_a_sign_stops_following_its_plan() {
    let lost = |plan: &PlanId| Alarm::SignLost {
        plan: plan.clone(),
        device: "s8".into(),
    };
    let partial = Some(PlanStatus::PartiallyApplied(["s8".into()].into()));

    // It goes dark.
    let mut bench = Bench::new();
    let (plan, _) = in_force(&mut bench);
    bench.road.faulty.insert("s8".into());
    bench.report();
    bench.wait(200);
    assert_eq!(bench.core.take_alarms(), [lost(&plan)]);
    assert_eq!(bench.core.plan_status(&plan), partial);
    // It works again, and still has the claim.
    bench.road.faulty.clear();
    bench.report();
    bench.wait(200);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
    assert_eq!(bench.core.take_alarms(), []);

    // It is silent.
    let mut bench = Bench::new();
    let (plan, _) = in_force(&mut bench);
    for _ in 0..4 {
        let mut report = bench.road.report();
        report.devices.retain(|d| d.device_id != "s8");
        bench.core.on_report(up(bench.now), &report);
        bench.wait(5_000);
    }
    assert_eq!(bench.core.take_alarms(), [lost(&plan)]);

    // It gave up the claim while nobody could reach it (INV-16).
    let mut bench = Bench::new();
    let (plan, _) = in_force(&mut bench);
    bench.wait(8_000);
    bench.road.claims.get_mut("s8").unwrap().clear();
    bench.report();
    bench.wait(1_300);
    assert_eq!(bench.core.take_alarms(), [lost(&plan)]);
    assert_eq!(bench.core.plan_status(&plan), partial);
}

#[test]
fn inv_14_a_refusal_that_comes_later_is_reported_against_the_plan() {
    let mut bench = Bench::new();
    let (plan, _) = in_force(&mut bench);
    let refusal = Refusal {
        value: None,
        reason: "blocked".into(),
        plan_id: plan.as_str().into(),
    };
    bench.road.refusals.insert("s8".into(), refusal.clone());
    bench.report();
    bench.wait(200);
    let alarm = Alarm::Rejected {
        plan: plan.clone(),
        device: "s8".into(),
        reason: "blocked".into(),
    };
    assert_eq!(bench.core.take_alarms(), std::slice::from_ref(&alarm));
    let partial = PlanStatus::PartiallyApplied(["s8".into()].into());
    assert_eq!(bench.core.plan_status(&plan), Some(partial));
    // It is accepted after all, and refused once more.
    bench.road.refusals.clear();
    bench.report();
    bench.wait(200);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
    bench.road.refusals.insert("s8".into(), refusal);
    bench.report();
    bench.wait(200);
    assert_eq!(bench.core.take_alarms(), [alarm]);
}

/// INV-29: the previous release does not repeat the plan's ID in its answer.
#[test]
fn inv_14_a_rejection_without_a_plan_id_still_counts() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    let mut ack = sent[0]
        .command
        .ack(AckResult::ControllerRejected, "blocked");
    ack.plan_id.clear();
    bench.core.on_ack(up(bench.now), &ack);
    let alarms = bench.core.take_alarms();
    assert!(matches!(&alarms[..], [Alarm::Rejected { plan: p, .. }] if *p == plan));
}

#[test]
fn inv_13_a_proposal_goes_out_of_date_when_a_skipped_sign_returns() {
    let mut bench = Bench::new();
    bench.road.faulty.insert("s7".into());
    bench.report();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    bench.road.faulty.clear();
    bench.report();
    assert_eq!(bench.confirm(id), Err(ConfirmError::Outdated));
}

/// The new node knew of the other plan, but not of the sign that conflicts.
#[test]
fn inv_20_a_proposal_goes_out_of_date_when_more_of_a_plan_comes_to_light() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 1));
    let (_, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    take_over(&mut bench, |d| !d.starts_with('l') || d.ends_with("-2"));
    let (id, proposal) = bench.propose(incident("i2", 4_300, 2));
    assert_eq!(proposal.conflicts, []);
    bench.report();
    assert_eq!(bench.confirm(id), Err(ConfirmError::Outdated));
    let (_, proposal) = bench.propose(incident("i2", 4_300, 2));
    assert_eq!(proposal.conflicts.len(), 1);
}

#[test]
fn a_proposal_without_signs_cannot_be_confirmed() {
    let mut bench = Bench::new();
    // Upstream of the first gantry.
    let (id, proposal) = bench.propose(incident("i1", 100, 3));
    assert!(proposal.devices.is_empty());
    assert_eq!(bench.confirm(id), Err(ConfirmError::Empty));
}

#[test]
fn inv_19_21_a_plan_cleared_only_in_part_stays_in_force_and_raises_an_alarm() {
    let mut bench = Bench::new();
    let (plan, sent) = in_force(&mut bench);
    take_over(&mut bench, |d| d != "s8");
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(releases.len(), sent.len() - 1);
    bench.obey(&releases);
    bench.wait(200);
    let devices: BTreeSet<DeviceId> = ["s8".into()].into();
    let alarm = Alarm::NotAcknowledged {
        plan: plan.clone(),
        devices: devices.clone(),
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    let partial = PlanStatus::PartiallyApplied(devices);
    assert_eq!(bench.core.plan_status(&plan), Some(partial));
    let active = bench.core.active_plans(up(bench.now));
    assert_eq!(
        active[&plan].keys().collect::<Vec<_>>(),
        [&DeviceId::new("s8")]
    );
    // The second time it reaches the last one too.
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(releases.len(), sent.len());
    bench.obey(&releases);
    bench.wait(200);
    assert!(bench.core.active_plans(up(bench.now)).is_empty());
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
}

#[test]
fn inv_19_a_clear_that_nobody_acknowledges() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    // Every sign answers, but no report arrives.
    for dispatch in &sent {
        bench.road.apply(dispatch);
        let ack = dispatch.command.ack(AckResult::Applied, "");
        bench.core.on_ack(up(bench.now), &ack);
    }
    // The node's own plan counts at once, so a proposal takes it into account.
    let active = bench.core.active_plans(up(bench.now));
    assert_eq!(active[&plan].len(), sent.len());
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(releases.len(), sent.len());
    bench.wait(PLAN_TIMEOUT);
    let alarms = bench.core.take_alarms();
    let all = |alarm: &Alarm| matches!(alarm, Alarm::NotAcknowledged { devices, .. } if devices.len() == sent.len());
    assert!(alarms.len() == 1 && all(&alarms[0]), "{alarms:?}");
    // It can be tried again.
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(releases.len(), sent.len());
    // The answers count before the reports do.
    bench.report();
    for dispatch in &releases {
        assert!(!bench.core.active_plans(up(bench.now)).is_empty());
        let ack = dispatch.command.ack(AckResult::Applied, "");
        bench.core.on_ack(up(bench.now), &ack);
    }
    assert!(bench.core.active_plans(up(bench.now)).is_empty());
}

#[test]
fn inv_21_a_late_report_does_not_undo_a_newer_one() {
    let mut bench = Bench::new();
    let mut report = bench.road.report();
    report.serial = 2;
    report.devices.iter_mut().for_each(|d| d.faulty = true);
    bench.core.on_report(up(bench.now), &report);
    report.serial = 1;
    report.devices.iter_mut().for_each(|d| d.faulty = false);
    bench.core.on_report(up(bench.now), &report);
    assert!(!bench.core.live().available(up(bench.now), &"s8".into()));
    // A later save goes before any serial number.
    report.revision += 1;
    bench.core.on_report(up(bench.now), &report);
    assert!(bench.core.live().available(up(bench.now), &"s8".into()));
}

/// The node that confirmed the plan is gone. The next one knows it from the event log.
#[test]
fn inv_14_a_sign_that_stops_following_a_plan_of_an_earlier_tenure() {
    let mut bench = Bench::new();
    let (plan, _) = in_force(&mut bench);
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    bench.wait_and_report(15);
    assert_eq!(bench.core.take_alarms(), []);
    let lost = |sign: &str| Alarm::SignLost {
        plan: plan.clone(),
        device: sign.into(),
    };
    bench.road.faulty.insert("s8".into());
    bench.wait_and_report(1);
    bench.road.claims.get_mut("s7").unwrap().clear();
    bench.wait_and_report(6);
    assert_eq!(bench.core.take_alarms(), [lost("s8"), lost("s7")]);
}

/// Spec 018, AC4: the lease store has forgotten an epoch that a cabinet has seen.
#[test]
fn inv_05_19_a_cabinet_that_has_seen_a_higher_epoch_is_told_of_once() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (_, sent) = bench.confirm(id).unwrap();
    // One of an earlier tenure says nothing about this one.
    let mut old = sent[0].command.ack(AckResult::StaleEpoch, "");
    old.epoch = 0;
    bench.core.on_ack(up(bench.now), &old);
    assert_eq!(bench.core.take_alarms(), []);
    for dispatch in &sent {
        let ack = dispatch.command.ack(AckResult::StaleEpoch, "");
        bench.core.on_ack(up(bench.now), &ack);
    }
    let device = DeviceId::new(&sent[0].command.device_id);
    let alarm = Alarm::EpochRefused { device, epoch: 1 };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    // One cabinet cannot take control away.
    bench.wait(20);
    assert_eq!(bench.core.in_control(up(bench.now)), Some(1));
}

/// What the node has decided by itself since the last call, as device and what it is told.
fn decided(bench: &mut Bench) -> Vec<(String, &'static str)> {
    let dispatches = bench.core.take_dispatches();
    bench.obey(&dispatches);
    let told = dispatches.iter().map(|dispatch| {
        let command = &dispatch.command;
        let what = match (command.action(), &command.value) {
            (CommandAction::ShowDefault, _) => "default",
            (CommandAction::Release, _) => "release",
            (_, Some(value)) if value.is_blank() => "blank",
            _ => "something else",
        };
        (command.device_id.clone(), what)
    });
    told.collect()
}

/// The same for so many seconds, in which the field processor reports.
fn decided_in(bench: &mut Bench, seconds: u64) -> Vec<(String, &'static str)> {
    let seconds = (0..seconds).flat_map(|_| {
        bench.wait_and_report(1);
        decided(bench)
    });
    seconds.collect()
}

/// ADR 0013, case 1.
#[test]
fn inv_33_a_sign_that_a_plan_skipped_is_blank_until_the_plan_ends() {
    let mut bench = Bench::new();
    bench.road.faulty.insert("s7".into());
    bench.report();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    // While it is dark, so that it is there when it lights up.
    bench.wait(200);
    assert_eq!(decided(&mut bench), [("s7".into(), "blank")]);
    assert_eq!(decided_in(&mut bench, 20), []);
    // That changes nothing about the plan, and nobody is told.
    assert_eq!(bench.core.take_alarms(), []);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
    assert_eq!(
        bench.core.active_plans(up(bench.now))[&plan].len(),
        sent.len()
    );

    // Nor does a new holder of the lease change it.
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    assert_eq!(decided_in(&mut bench, 20), []);
    assert_eq!(bench.core.take_alarms(), []);
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    bench.obey(&releases);
    bench.wait(200);
    assert_eq!(decided(&mut bench), [("s7".into(), "release")]);
    assert_eq!(decided_in(&mut bench, 20), []);
    assert_eq!(bench.core.take_alarms(), []);
}

/// ADR 0013, cases 2 and 3: the site in control says when nothing is missing.
#[test]
fn inv_33_unknown_signs_show_defaults_once_the_log_has_been_compared() {
    let mut bench = Bench::new();
    bench.road.unknown.extend(["s1".into(), "s2".into()]);
    let speed = Value::SpeedKmh(50).into();
    let set = bench.core.command(at(bench.now), &"s2".into(), Some(speed));
    bench.obey(&[set.unwrap()]);
    bench.road.overrides.clear();
    bench.wait_and_report(11);
    assert_eq!(decided(&mut bench), []);
    // An operator had set s2. They are told before it shows anything else.
    bench.wait_and_report(1);
    bench.wait(1_000);
    let told = decided(&mut bench);
    assert_eq!(told, [("s1".into(), "default")]);
    assert_eq!(decided_in(&mut bench, 20), [("s2".into(), "default")]);
    let alarm = Alarm::OverrideDiffers {
        device: "s2".into(),
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
}

/// Spec 019, A6: a sign that let go of a plan no longer knows its part of it.
#[test]
fn inv_33_a_sign_that_lost_its_part_of_a_plan_is_blank() {
    let mut bench = Bench::new();
    let (plan, sent) = in_force(&mut bench);
    bench.wait_and_report(20);
    bench.core.take_alarms();
    let lost: DeviceId = "s7".into();
    bench.road.claims.get_mut(&lost).unwrap().clear();
    bench.road.unknown.insert(lost.clone());
    bench.report();
    bench.wait(200);
    assert_eq!(decided(&mut bench), [("s7".into(), "blank")]);
    // Nothing else is missing.
    bench.wait(200);
    assert_eq!(decided(&mut bench), [("s7".into(), "default")]);
    // That is not following the plan.
    let alarm = Alarm::SignLost {
        plan: plan.clone(),
        device: lost.clone(),
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    assert_eq!(decided_in(&mut bench, 20), []);
    assert_eq!(
        bench.core.active_plans(up(bench.now))[&plan].len(),
        sent.len() - 1
    );
    // It had a part, so it is told with the others that the plan is over.
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(releases.len(), sent.len());
    bench.obey(&releases);
    assert_eq!(decided_in(&mut bench, 20), []);
}

/// Spec 019, A9: a field processor of the release before does not know blank.
#[test]
fn inv_29_33_a_refusal_of_blank_is_not_asked_for_again_all_the_time() {
    let mut bench = Bench::new();
    bench.road.faulty.insert("s7".into());
    bench.report();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (_, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    let mut asked = 0;
    for _ in 0..59 {
        bench.report();
        bench.wait(1_000);
        for dispatch in bench.core.take_dispatches() {
            asked += 1;
            let ack = dispatch.command.ack(AckResult::Malformed, "no value");
            bench.core.on_ack(up(bench.now), &ack);
        }
    }
    assert_eq!(asked, 1);
    assert_eq!(bench.core.take_alarms(), []);
    // It may have been upgraded since.
    bench.wait_and_report(3);
    assert_eq!(decided(&mut bench), [("s7".into(), "blank")]);
}
