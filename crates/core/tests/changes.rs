//! Plans that an operator changes while they are in force: INV-18, INV-19 and INV-32 (spec 034).
#![allow(clippy::unwrap_used)]

mod common;

use caudalis_control::{Changes, Proposal};
use caudalis_core::{Alarm, ConfirmError, Dispatch, PlanStatus, ProposalId, ProposeError};
use caudalis_proto::PlanId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{CommandAction, OutputValue};
use caudalis_proto::log::event::Change;
use common::{Bench, PLAN_TIMEOUT, at, incident, up};

fn kmh(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

/// A plan that every sign shows.
fn in_force(bench: &mut Bench) -> (PlanId, Proposal) {
    let (id, proposal) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    bench.wait(10);
    (plan, proposal)
}

/// The same incident with another lane closed as well, and a limit of 60.
fn change(bench: &mut Bench, plan: &PlanId) -> (ProposalId, Proposal) {
    let mut incident = incident("i1", 4_200, 3);
    incident.blocked_lanes.insert(2);
    let changes = Changes {
        incident_kmh: Some(60),
        replaces: Some(plan.clone()),
        ..Changes::default()
    };
    let now = at(bench.now);
    let (id, proposal) = bench.core.propose_changed(now, incident, changes).unwrap();
    (id, proposal.clone())
}

fn releases(dispatches: &[Dispatch]) -> usize {
    let commands = dispatches.iter().map(|d| d.command.action());
    commands.filter(|a| *a == CommandAction::Release).count()
}

fn blocked(bench: &Bench) -> Vec<u32> {
    let incident = bench.core.projection().incident(&"i1".into()).cloned();
    incident.unwrap().blocked_lanes
}

/// AC4.
#[test]
fn inv_18_19_the_plan_before_goes_once_every_sign_has_the_new_one() {
    let mut bench = Bench::new();
    let (before, old) = in_force(&mut bench);
    let (id, proposal) = change(&mut bench, &before);
    // INV-32: nothing yet, and the incident is as it was.
    bench.wait(10);
    assert_eq!(bench.core.take_dispatches().len(), 0);
    assert_eq!(blocked(&bench), [3]);

    let (plan, sent) = bench.core.on_behalf_of("kim", |core| {
        core.confirm(at(bench.now), id, false).unwrap()
    });
    assert_eq!(sent.len(), proposal.devices.len());
    assert_eq!(releases(&sent), 0);
    for dispatch in &sent {
        let proposed = &proposal.devices[dispatch.command.device_id.as_str()];
        assert_eq!(dispatch.command.value.as_ref(), Some(&proposed.value));
    }
    assert_eq!(blocked(&bench), [2, 3]);

    // One sign has not answered yet.
    let (last, others) = sent.split_last().unwrap();
    bench.obey(others);
    bench.wait(500);
    assert_eq!(bench.core.take_dispatches().len(), 0);
    bench.obey(std::slice::from_ref(last));
    bench.wait(1);
    let gone = bench.core.take_dispatches();
    assert_eq!(
        (releases(&gone), gone.len()),
        (old.devices.len(), old.devices.len())
    );
    bench.obey(&gone);
    bench.wait(500);
    let active = bench.core.active_plans(up(bench.now));
    assert_eq!(active.keys().collect::<Vec<_>>(), [&plan]);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
    let replaced = Alarm::PlanReplaced {
        plan: plan.clone(),
        before: before.clone(),
    };
    assert_eq!(bench.core.take_alarms(), [replaced]);
    // The operator who changed it is the one who ended the plan before.
    let log = bench.disk.stored.borrow();
    let events = log.records.iter().map(|r| r.read().unwrap());
    let deleted = events.filter(|e| matches!(e.change, Some(Change::Deletion(_))));
    let deleted: Vec<_> = deleted.map(|e| (e.entity_id, e.operator)).collect();
    assert_eq!(deleted, [(format!("plan/{before}"), "kim".to_owned())]);
    drop(log);

    // It can be changed again from where it is.
    let (incident, changes) = bench.core.changes_of(&plan).unwrap();
    assert_eq!(incident.blocked_lanes, [2, 3].into());
    assert_eq!(changes.incident_kmh, Some(60));
    assert!(bench.core.changes_of(&before).is_none());
}

/// AC4, A5.
#[test]
fn inv_19_the_plan_before_stays_if_a_sign_does_not_confirm() {
    let mut bench = Bench::new();
    let (before, _) = in_force(&mut bench);
    let (id, _) = change(&mut bench, &before);
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent[1..]);
    bench.wait(PLAN_TIMEOUT + 10);
    assert_eq!(bench.core.take_dispatches().len(), 0);
    let active = bench.core.active_plans(up(bench.now));
    assert_eq!(active.len(), 2);
    let alarms = bench.core.take_alarms();
    let incomplete = Alarm::ChangeIncomplete {
        plan,
        before: before.clone(),
    };
    assert!(alarms.contains(&incomplete), "{alarms:?}");
    // By hand it goes all the same.
    let gone = bench.core.clear(at(bench.now), &before).unwrap();
    assert!(releases(&gone) > 0);
}

/// A5: the next holder finds both.
#[test]
fn inv_19_losing_control_leaves_both() {
    let mut bench = Bench::new();
    let (before, _) = in_force(&mut bench);
    let (id, _) = change(&mut bench, &before);
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent[1..]);
    bench.store.revoke_expired(up(bench.now + 60_000));
    bench.now += 60_000;
    bench.tick();
    let alarms = bench.core.take_alarms();
    let incomplete = Alarm::ChangeIncomplete { plan, before };
    assert!(alarms.contains(&incomplete), "{alarms:?}");
}

/// The plan has to be there, when the change is proposed and when it is confirmed.
#[test]
fn only_a_plan_in_force_can_be_changed() {
    let mut bench = Bench::new();
    let (before, _) = in_force(&mut bench);
    let (id, _) = change(&mut bench, &before);
    let gone = bench.core.clear(at(bench.now), &before).unwrap();
    bench.obey(&gone);
    assert_eq!(bench.confirm(id), Err(ConfirmError::Outdated));
    let changes = Changes {
        replaces: Some(before),
        ..Changes::default()
    };
    let now = at(bench.now);
    let answer = bench
        .core
        .propose_changed(now, incident("i1", 4_200, 3), changes);
    assert_eq!(answer.unwrap_err(), ProposeError::NoSuchPlan);
}

/// INV-18: a sign set by hand is sent as it was confirmed, and one left out is not sent at all.
#[test]
fn inv_18_what_was_set_by_hand_is_sent() {
    let mut bench = Bench::new();
    let changes = Changes {
        signs: [("s8".into(), Some(kmh(30))), ("s6".into(), None)].into(),
        ..Changes::default()
    };
    let now = at(bench.now);
    let answer = bench
        .core
        .propose_changed(now, incident("i1", 4_200, 3), changes);
    let (id, _) = answer.unwrap();
    let refused = bench.confirm(id);
    assert!(
        matches!(refused, Err(ConfirmError::Warnings(_))),
        "{refused:?}"
    );
    let now = at(bench.now);
    let (_, sent) = bench
        .core
        .confirm_anyway(now, id, false, "roadworks")
        .unwrap();
    let value = |sign: &str| {
        let sent = sent.iter().find(|d| d.command.device_id == sign);
        sent.map(|d| d.command.value.clone().unwrap())
    };
    assert_eq!((value("s8"), value("s6")), (Some(kmh(30)), None));
}
