//! Response plans in the core: INV-14, INV-18, INV-19, INV-21 and INV-32.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{Conflict, Incident, IncidentKind, PlanState, Proposal, RoadModel, fixture};
use caudalis_core::{
    Alarm, ClearError, CommandStatus, Commander, ConfirmError, DEFAULT_VALIDITY, Dispatch,
    PlanStatus, ProposalId, SiteConfig, SiteCore,
};
use caudalis_lease::{LeaseConfig, LeaseManager, MemoryStore, Scope, StoreReply};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, CommandAction, DeviceReport, PlanClaim, PlanValue, Refusal, Slots, StateReport,
};
use caudalis_proto::{DeviceId, Now, PlanId, Timestamp, Uptime};

const PLAN_TIMEOUT: u64 = 3_000;

fn up(millis: u64) -> Uptime {
    Uptime::from_millis(millis)
}

fn at(millis: u64) -> Now {
    Now {
        wall: Timestamp::from_millis(1_000_000 + millis),
        uptime: up(millis),
    }
}

fn road_devices(road: &RoadModel) -> BTreeSet<DeviceId> {
    road.corridors[fixture::CORRIDOR]
        .gantries
        .iter()
        .flat_map(|g| g.speed.iter().chain(g.lanes.values()).chain(&g.message))
        .cloned()
        .collect()
}

/// Every device of the fixture road, on one obedient field processor.
struct Road {
    revision: u64,
    claims: BTreeMap<DeviceId, BTreeMap<String, PlanValue>>,
    faulty: BTreeSet<DeviceId>,
    refusals: BTreeMap<DeviceId, Refusal>,
}

impl Road {
    fn new() -> Self {
        let devices = road_devices(&fixture::road());
        Self {
            revision: 0,
            claims: devices.into_iter().map(|d| (d, BTreeMap::new())).collect(),
            faulty: BTreeSet::new(),
            refusals: BTreeMap::new(),
        }
    }

    fn apply(&mut self, dispatch: &Dispatch) {
        let command = &dispatch.command;
        let claims = self.claims.get_mut(command.device_id.as_str()).unwrap();
        let plan: PlanClaim = command.plan.clone().unwrap();
        self.revision += 1;
        if command.action() == CommandAction::Release {
            claims.remove(&plan.plan_id);
        } else {
            let value = PlanValue {
                claim: Some(plan.clone()),
                value: command.value.clone(),
            };
            claims.insert(plan.plan_id, value);
        }
    }

    fn report(&self) -> StateReport {
        let devices = self.claims.iter().map(|(device, claims)| DeviceReport {
            device_id: device.as_str().into(),
            output: None,
            slots: Some(Slots {
                plans: claims.values().cloned().collect(),
                ..Slots::default()
            }),
            faulty: self.faulty.contains(device),
            refusal: self.refusals.get(device).cloned(),
        });
        StateReport {
            field_processor_id: "fp1".into(),
            revision: self.revision,
            serial: 0,
            snapshot: true,
            devices: devices.collect(),
        }
    }
}

struct Bench {
    now: u64,
    store: MemoryStore,
    core: SiteCore,
    road: Road,
}

impl Bench {
    /// A node in control that has heard from every device.
    fn new() -> Self {
        let mut bench = Self {
            now: 0,
            store: MemoryStore::default(),
            core: core("a1", 100),
            road: Road::new(),
        };
        bench.wait(5);
        bench.core.on_report(up(bench.now), &bench.road.report());
        bench
    }

    /// Lets time pass with a tick every millisecond.
    fn wait(&mut self, millis: u64) {
        for _ in 0..millis {
            self.now += 1;
            self.tick();
        }
    }

    fn tick(&mut self) {
        let now = at(self.now);
        if let Some(request) = self.core.on_tick(now) {
            let outcome = self.store.apply(now.uptime, &request.scope, &request.op);
            let id = request.id;
            self.core
                .on_store_reply(now.uptime, &StoreReply { id, outcome });
        }
    }

    fn propose(&mut self, incident: Incident) -> (ProposalId, Proposal) {
        let (id, proposal) = self.core.propose(at(self.now), incident).unwrap();
        (id, proposal.clone())
    }

    fn confirm(&mut self, id: ProposalId) -> Result<(PlanId, Vec<Dispatch>), ConfirmError> {
        self.core.confirm(at(self.now), id, false)
    }

    /// The signs do as they are told, answer, and report.
    fn obey(&mut self, dispatches: &[Dispatch]) {
        for dispatch in dispatches {
            self.road.apply(dispatch);
            let ack = dispatch.command.ack(AckResult::Applied, "");
            self.core.on_ack(&ack);
        }
        self.report();
    }

    fn report(&mut self) {
        self.core.on_report(up(self.now), &self.road.report());
    }
}

fn core(node: &str, boot: u64) -> SiteCore {
    let config = LeaseConfig::new(Scope("all".into()), node.into(), "a".into(), 3);
    let lease = LeaseManager::new(config, boot, up(0));
    let commander = Commander::new(lease, vec!["a1".into(), "b1".into()], DEFAULT_VALIDITY);
    let planner = PlanState {
        road: fixture::road(),
        ..PlanState::default()
    };
    let config = SiteConfig {
        plan_timeout: Duration::from_millis(PLAN_TIMEOUT),
    };
    SiteCore::new(config, commander, planner)
}

fn incident(id: &str, position_m: u32, lane: u8) -> Incident {
    Incident {
        id: id.into(),
        kind: IncidentKind::Accident,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: [lane].into(),
    }
}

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
    bench.core = core("a2", 200);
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
    bench.core = core("a2", 200);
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
    bench.wait(10);
    assert_eq!(bench.core.take_alarms(), [lost(&plan)]);
    assert_eq!(bench.core.plan_status(&plan), partial);
    // It works again, and still has the claim.
    bench.road.faulty.clear();
    bench.report();
    bench.wait(10);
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
    bench.wait(1_100);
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
    bench.wait(10);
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
    bench.wait(10);
    assert_eq!(bench.core.plan_status(&plan), Some(PlanStatus::Applied));
    bench.road.refusals.insert("s8".into(), refusal);
    bench.report();
    bench.wait(10);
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
    bench.core.on_ack(&ack);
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
    bench.wait(10);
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
    bench.wait(10);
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
        bench.core.on_ack(&ack);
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
        bench.core.on_ack(&ack);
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
