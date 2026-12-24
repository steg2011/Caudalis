//! Spec 004: what operators do is in the event log, and the log agrees with the road.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use caudalis_core::{Alarm, ClearError, ConfirmError, Dispatch, ProposeError};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, OutputValue};
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{Deletion, Event, LogRecord};
use caudalis_proto::{DeviceId, EventId, Message, PlanId};
use common::{Bench, Disk, at, core, incident, up};

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

fn command(bench: &mut Bench, value: Option<OutputValue>) -> Dispatch {
    let now = at(bench.now);
    bench.core.command(now, &"s1".into(), value).unwrap()
}

fn overrides(bench: &Bench) -> Vec<Option<OutputValue>> {
    let overrides = bench.core.projection().overrides();
    let sets = overrides.get("s1").into_iter().flatten();
    sets.map(|(_, set)| set.value.clone()).collect()
}

fn plans(bench: &Bench) -> Vec<PlanId> {
    bench.core.projection().plans().into_keys().collect()
}

fn devices(dispatches: &[Dispatch]) -> BTreeSet<DeviceId> {
    let devices = dispatches.iter().map(|d| &d.command.device_id);
    devices.map(DeviceId::new).collect()
}

#[test]
fn every_operator_action_is_an_event() {
    let mut bench = Bench::new();
    let (id, proposal) = bench.propose(incident("i1", 4_200, 3));
    let open = bench.core.projection().incident(&"i1".into()).cloned();
    assert_eq!(open.unwrap().blocked_lanes, [3]);
    let (plan, sent) = bench.confirm(id).unwrap();
    // INV-18: the log has the very claims that were sent.
    let logged = bench.core.projection().plans()[&plan].clone();
    assert_eq!(logged.incident_id, "i1");
    assert_eq!(logged.road_version, proposal.road_version);
    for (sign, dispatch) in logged.signs.iter().zip(&sent) {
        let claim = sign.claim.as_ref().unwrap();
        assert_eq!(sign.device_id, dispatch.command.device_id);
        assert_eq!(claim.claim, dispatch.command.plan);
        assert_eq!(claim.value, dispatch.command.value);
    }
    assert_eq!(logged.signs.len(), sent.len());

    for value in [Some(kmh(50)), Some(kmh(70)), None] {
        command(&mut bench, value.clone());
        assert_eq!(overrides(&bench), Vec::from_iter(value.map(Some)));
    }
    bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(plans(&bench), []);
    // An algorithm is no operator.
    let events = bench.disk.stored.borrow().records.len();
    let now = at(bench.now);
    let device = "s1".into();
    bench
        .core
        .algorithm_command(now, &device, Some(kmh(60)))
        .unwrap();
    assert_eq!(bench.disk.stored.borrow().records.len(), events);
}

#[test]
fn inv_22_a_closed_incident_stays_closed() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let i1 = "i1".into();
    bench.core.close_incident(at(bench.now), &i1).unwrap();
    let again = bench.core.close_incident(at(bench.now), &i1);
    assert_eq!(again, Err(ClearError::Unknown));
    assert!(bench.confirm(id).is_err());
    let now = at(bench.now);
    let repeated = bench.core.propose(now, incident("i1", 4_200, 3));
    assert_eq!(repeated.err(), Some(ProposeError::Closed));
}

#[test]
fn a_full_disk_does_not_stop_the_operator() {
    let mut bench = Bench::new();
    *bench.disk.full.borrow_mut() = true;
    command(&mut bench, Some(kmh(50)));
    command(&mut bench, Some(kmh(60)));
    bench.wait(5);
    assert_eq!(overrides(&bench), [Some(kmh(60))]);
    assert_eq!(bench.disk.stored.borrow().records.len(), 0);
    *bench.disk.full.borrow_mut() = false;
    bench.wait(1);
    let ids = |disk: &Disk| {
        let stored = disk.stored.borrow();
        let ids = stored.records.iter().map(|r| r.event_id().index);
        ids.collect::<Vec<_>>()
    };
    assert_eq!(ids(&bench.disk), [1, 2, 3]);
}

/// AC10: the log came across.
#[test]
fn adr_0008_the_next_holder_tells_which_signs_lack_their_plan() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    let (arrived, lost) = sent.split_at(sent.len() - 2);
    bench.obey(arrived);
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    bench.wait_and_report(11);
    assert_eq!(bench.core.take_alarms(), []);
    bench.wait_and_report(2);
    let alarm = Alarm::NotAcknowledged {
        plan: plan.clone(),
        devices: devices(lost),
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    // Once.
    bench.wait_and_report(20);
    assert_eq!(bench.core.take_alarms(), []);
    assert_eq!(plans(&bench), std::slice::from_ref(&plan));
    // To clear it, all of them are told, in case the claim arrives yet.
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(devices(&releases), devices(&sent));
}

/// AC10: the log did not come across.
#[test]
fn adr_0008_claims_whose_events_were_lost_are_recorded() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    let set = command(&mut bench, Some(kmh(50)));
    bench.obey(&sent);
    bench.obey(&[set]);
    let claims = bench.core.projection().plans()[&plan].signs.clone();
    bench.replace("a2", Disk::default());
    bench.wait_and_report(11);
    assert_eq!(plans(&bench), []);
    bench.wait_and_report(2);
    assert_eq!(overrides(&bench), [Some(kmh(50))]);
    assert!(bench.core.projection().plans()[&plan].recovered);
    let mut found = bench.core.projection().plans()[&plan].signs.clone();
    let mut claims = claims;
    claims.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    found.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    assert_eq!(found, claims);
    let device = DeviceId::new("s1");
    let alarm = Alarm::OverrideDiffers { device };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    // That was all there was to do.
    let events = bench.disk.stored.borrow().records.len();
    bench.wait_and_report(20);
    assert_eq!(bench.disk.stored.borrow().records.len(), events);
}

/// AC10: it never reached the road, or the road has let go of it.
#[test]
fn adr_0008_what_no_sign_holds_is_dropped_from_the_log() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    command(&mut bench, Some(kmh(50)));
    // Silence is no proof.
    bench.wait(20_000);
    assert_eq!(plans(&bench), std::slice::from_ref(&plan));
    // The operator was told when the plan timed out, and is not told again.
    let devices = devices(&sent);
    let not_acknowledged = Alarm::NotAcknowledged { plan, devices };
    assert_eq!(bench.core.take_alarms(), [not_acknowledged]);
    bench.wait_and_report(6);
    assert_eq!(plans(&bench), []);
    assert_eq!(overrides(&bench), []);
    let device = DeviceId::new("s1");
    assert_eq!(
        bench.core.take_alarms(),
        [Alarm::OverrideDiffers { device }]
    );
}

/// AC10: the same after a takeover. The node that would have said so is gone.
#[test]
fn inv_19_a_plan_is_not_dropped_without_a_word() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    command(&mut bench, Some(kmh(50)));
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    bench.wait_and_report(20);
    assert_eq!(plans(&bench), []);
    let devices = devices(&sent);
    let device = DeviceId::new("s1");
    let expected = [
        Alarm::NotAcknowledged { plan, devices },
        Alarm::OverrideDiffers { device },
    ];
    assert_eq!(bench.core.take_alarms(), expected);
}

/// AC10: commands of the last holder may land after the last report.
#[test]
fn adr_0008_an_old_report_does_not_remove_a_plan() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    let set = command(&mut bench, Some(kmh(50)));
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    bench.wait(1_000);
    bench.report();
    sent.iter().chain([&set]).for_each(|d| bench.road.apply(d));
    // No report gets through for a while.
    bench.wait(15_000);
    bench.wait_and_report(20);
    assert_eq!(plans(&bench), [plan]);
    assert_eq!(overrides(&bench), [Some(kmh(50))]);
}

/// AC2: the proposal is older than the news.
#[test]
fn inv_22_no_plan_for_an_incident_closed_elsewhere() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let event = Event {
        entity_id: "incident/i1".into(),
        change: Some(Change::Deletion(Deletion::default())),
        ..Event::default()
    };
    let record = LogRecord {
        id: Some(EventId { epoch: 9, index: 1 }.into()),
        event: event.encode_to_vec().into(),
    };
    let projection = bench.core.replica_mut().projection_mut();
    projection.apply(&record).unwrap();
    assert_eq!(bench.confirm(id).err(), Some(ConfirmError::Closed));
}

/// AC10: a standby works out a response, and then gets control.
#[test]
fn a_plan_never_refers_to_an_incident_that_is_not_in_the_log() {
    let mut bench = Bench::new();
    let mut standby = core("a2", 9, Disk::default());
    standby.on_tick(at(bench.now));
    standby.on_report(up(bench.now), &bench.road.report());
    let (id, _) = standby
        .propose(at(bench.now), incident("i1", 4_200, 3))
        .unwrap();
    std::mem::swap(&mut bench.core, &mut standby);
    bench.now += 10_000;
    bench.report();
    bench.wait(5);
    let (_, _) = bench.confirm(id).unwrap();
    assert!(bench.core.projection().incident(&"i1".into()).is_some());
}

#[test]
fn a_command_just_sent_is_not_taken_back() {
    let mut bench = Bench::new();
    bench.wait_and_report(14);
    command(&mut bench, Some(kmh(50)));
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, _) = bench.confirm(id).unwrap();
    // The road does not show them yet. It has ten seconds in which it may.
    bench.wait_and_report(11);
    assert_eq!(overrides(&bench), [Some(kmh(50))]);
    assert_eq!(plans(&bench), [plan]);
}

/// AC10: a sign was not told, or did not listen, when the plan was cleared.
#[test]
fn inv_22_a_cleared_plan_still_on_the_road_raises_an_alarm_and_stays_deleted() {
    let mut bench = Bench::new();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    let releases = bench.core.clear(at(bench.now), &plan).unwrap();
    let (obeyed, lost) = releases.split_at(releases.len() - 1);
    bench.obey(obeyed);
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    bench.wait_and_report(30);
    let devices = devices(lost);
    let alarm = Alarm::NotAcknowledged {
        plan: plan.clone(),
        devices,
    };
    assert_eq!(bench.core.take_alarms(), [alarm]);
    assert_eq!(plans(&bench), []);
    // The operator can clear what is left.
    let again = bench.core.clear(at(bench.now), &plan).unwrap();
    assert_eq!(again.len(), 1);
}

/// AC10: a sign the plan went around comes back under the next holder.
#[test]
fn a_skipped_sign_is_still_watched_after_a_takeover() {
    let mut bench = Bench::new();
    bench.road.faulty.insert("s7".into());
    bench.report();
    let (id, _) = bench.propose(incident("i1", 4_200, 3));
    let (plan, sent) = bench.confirm(id).unwrap();
    bench.obey(&sent);
    let disk = bench.disk.clone();
    bench.replace("a2", disk);
    bench.wait_and_report(1);
    assert_eq!(bench.core.take_alarms(), []);
    bench.road.faulty.clear();
    bench.wait_and_report(2);
    let device = "s7".into();
    let alarm = Alarm::SkippedSignReturned { plan, device };
    assert_eq!(bench.core.take_alarms(), [alarm]);
}

#[test]
fn a_refused_override_does_not_stay_in_the_log() {
    let mut bench = Bench::new();
    let set = command(&mut bench, Some(kmh(50)));
    let ack = set.command.ack(AckResult::ControllerRejected, "blocked");
    bench.core.on_ack(up(bench.now), &ack);
    bench.wait_and_report(18);
    assert_eq!(overrides(&bench), []);
}

/// AC5: nobody has answered yet.
#[test]
fn inv_24_a_node_that_is_not_ready_serves_no_operator() {
    let mut core = core("a1", 1, Disk::default());
    let refused = core.propose(at(0), incident("i1", 4_200, 3)).err();
    assert_eq!(refused, Some(ProposeError::NotReady));
    // Without peers it is ready at the first tick, though not in control.
    core.on_tick(at(1));
    assert!(core.commander().authority(up(1)).is_none());
    assert!(core.propose(at(1), incident("i1", 4_200, 3)).is_ok());
    assert!(core.projection().incident(&"i1".into()).is_none());
}
