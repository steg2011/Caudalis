//! Slots and claims at the field processor: INV-10, INV-11, INV-12, INV-14, INV-15, INV-16
//! and INV-31, and what the agent reports about them.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use caudalis_fp_agent::{
    Agent, AgentConfig, AgentEvent, Claim, ControllerRejection, DeviceConfig, DeviceKind,
    MaintenanceError, SignDriver, Slots, StateStore, StoreError,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, AgentState, Command, CommandAction, DeviceState, LaneState, OutputValue, PlanClaim,
    SourceClass, StateReport,
};
use caudalis_proto::{Bytes, DeviceId, Message, Now, Timestamp, Uptime};
use proptest::prelude::*;

#[derive(Default)]
struct Cabinet {
    showing: BTreeMap<DeviceId, OutputValue>,
    /// Every change of display, in order.
    changes: Vec<(DeviceId, OutputValue)>,
    refuses: BTreeSet<OutputKey>,
    /// There is no way to the controllers.
    unreachable: bool,
    /// How often a controller refused.
    refusals: u32,
    dark: bool,
    disk: Option<Bytes>,
    disk_full: bool,
    /// How many more saves work.
    saves_left: Option<u32>,
}

/// `OutputValue` has no order, so its text stands in for it.
type OutputKey = String;

fn key(value: &OutputValue) -> OutputKey {
    format!("{value:?}")
}

#[derive(Clone, Default)]
struct Bench(Rc<RefCell<Cabinet>>);

impl SignDriver for Bench {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let mut cabinet = self.0.borrow_mut();
        if cabinet.unreachable {
            return Err(ControllerRejection::Unreachable("no driver".into()));
        }
        if cabinet.refuses.contains(&key(value)) {
            cabinet.refusals += 1;
            return Err(ControllerRejection::Refused("bad frame".into()));
        }
        let before = cabinet.showing.insert(device.clone(), value.clone());
        if before.as_ref() != Some(value) {
            cabinet.changes.push((device.clone(), value.clone()));
        }
        Ok(())
    }

    fn healthy(&self, _: &DeviceId) -> bool {
        !self.0.borrow().dark
    }
}

impl StateStore for Bench {
    fn load(&self) -> Result<Option<Bytes>, StoreError> {
        Ok(self.0.borrow().disk.clone())
    }

    fn save(&mut self, state: Bytes) -> Result<(), StoreError> {
        let mut cabinet = self.0.borrow_mut();
        if cabinet.disk_full {
            return Err(StoreError("disk full".into()));
        }
        if let Some(left) = &mut cabinet.saves_left {
            if *left == 0 {
                return Err(StoreError("disk full".into()));
            }
            *left -= 1;
        }
        cabinet.disk = Some(state);
        Ok(())
    }
}

const ALGORITHM_TIMEOUT: u64 = 20_000;
const HOLD: u64 = 60_000;

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

fn lane(state: LaneState) -> OutputValue {
    Value::Lane(state.into()).into()
}

fn blank() -> OutputValue {
    OutputValue::blank()
}

fn text(text: &str) -> OutputValue {
    Value::Text(text.into()).into()
}

fn at(millis: u64) -> Uptime {
    Uptime::from_millis(millis)
}

/// No command here is ever late.
const WALL: Timestamp = Timestamp::from_millis(0);

impl Bench {
    /// One whose field processor has run before, and whose signs may show their defaults.
    fn settled() -> Self {
        let bench = Self::default();
        bench.0.borrow_mut().disk = Some(common::settled(&DEVICES));
        bench
    }

    fn start(&self, now: u64) -> Agent<Bench, Bench> {
        self.start_with(now, ALGORITHM_TIMEOUT)
    }

    fn start_with(&self, now: u64, algorithm_timeout: u64) -> Agent<Bench, Bench> {
        let device = |kind, default, fallback| DeviceConfig {
            kind,
            default,
            fallback,
        };
        let config = AgentConfig {
            id: "fp1".into(),
            devices: BTreeMap::from([
                (
                    "s1".into(),
                    device(DeviceKind::Speed, kmh(100), Some(kmh(90))),
                ),
                (
                    "l1".into(),
                    device(DeviceKind::Lane, lane(LaneState::Open), None),
                ),
                ("m1".into(), device(DeviceKind::Message, text(""), None)),
            ]),
            expiry_tolerance: Duration::ZERO,
            algorithm_timeout: Duration::from_millis(algorithm_timeout),
            claim_hold: Duration::from_millis(HOLD),
            snapshot_every: Duration::from_secs(5),
        };
        let started = Now {
            wall: WALL,
            uptime: at(now),
        };
        Agent::start(config, self.clone(), self.clone(), now + 1, started).unwrap()
    }

    fn showing(&self, device: &str) -> OutputValue {
        self.0.borrow().showing.get(device).cloned().unwrap()
    }

    fn refuse(&self, value: &OutputValue) {
        self.0.borrow_mut().refuses.insert(key(value));
    }

    fn accept_everything(&self) {
        self.0.borrow_mut().refuses.clear();
    }

    fn changes(&self) -> usize {
        self.0.borrow().changes.len()
    }
}

/// Numbers commands, so that a test only says what it wants.
#[derive(Default)]
struct Centre {
    sequence: u64,
}

impl Centre {
    fn command(
        &mut self,
        device: &str,
        source: SourceClass,
        plan: Option<PlanClaim>,
        value: Option<OutputValue>,
    ) -> Command {
        self.sequence += 1;
        let action = match value {
            Some(_) => CommandAction::Set,
            None => CommandAction::Release,
        };
        Command {
            device_id: device.into(),
            epoch: Some(1),
            sequence: Some(self.sequence),
            expires_at_ms: Some(1_000_000),
            source_class: Some(source.into()),
            value,
            action: action.into(),
            plan,
        }
    }

    /// Nothing is missing (ADR 0013).
    fn show_default(&mut self, device: &str) -> Command {
        let mut command = self.command(device, SourceClass::Algorithm, None, None);
        command.set_action(CommandAction::ShowDefault);
        command
    }

    fn operator(&mut self, device: &str, value: Option<OutputValue>) -> Command {
        self.command(device, SourceClass::Operator, None, value)
    }

    fn algorithm(&mut self, device: &str, value: Option<OutputValue>) -> Command {
        self.command(device, SourceClass::Algorithm, None, value)
    }

    fn plan(&mut self, device: &str, plan: &str, value: Option<OutputValue>) -> Command {
        self.ranked_plan(device, plan, 0, 0, value)
    }

    fn ranked_plan(
        &mut self,
        device: &str,
        plan: &str,
        priority: u32,
        distance_m: u32,
        value: Option<OutputValue>,
    ) -> Command {
        let claim = PlanClaim {
            plan_id: plan.into(),
            priority,
            distance_m,
        };
        self.command(device, SourceClass::ResponsePlan, Some(claim), value)
    }
}

/// Sends a command that must be applied.
fn apply(agent: &mut Agent<Bench, Bench>, command: &Command) {
    let ack = agent.on_command(WALL, command);
    assert_eq!(ack.result(), AckResult::Applied, "{}", ack.detail);
}

#[test]
fn inv_10_the_highest_occupied_slot_drives_the_sign() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    assert_eq!(bench.showing("s1"), kmh(100));
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(80))));
    assert_eq!(bench.showing("s1"), kmh(80));
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    // Lower slots do not show through, even with a lower speed.
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(30))));
    assert_eq!(bench.showing("s1"), kmh(60));
    apply(&mut agent, &centre.operator("s1", Some(kmh(70))));
    assert_eq!(bench.showing("s1"), kmh(70));
    agent.set_maintenance(&"s1".into(), Some(kmh(50))).unwrap();
    apply(&mut agent, &centre.operator("s1", Some(kmh(120))));
    assert_eq!(bench.showing("s1"), kmh(50));

    agent.set_maintenance(&"s1".into(), None).unwrap();
    assert_eq!(bench.showing("s1"), kmh(120));
    apply(&mut agent, &centre.operator("s1", None));
    assert_eq!(bench.showing("s1"), kmh(60));
    apply(&mut agent, &centre.plan("s1", "p", None));
    assert_eq!(bench.showing("s1"), kmh(30));
    apply(&mut agent, &centre.algorithm("s1", None));
    assert_eq!(bench.showing("s1"), kmh(100));
}

/// The whole order, also of slots that the agent never has occupied together.
#[test]
fn inv_10_each_slot_gives_way_to_the_one_above() {
    let claim = Claim {
        value: kmh(60),
        priority: 0,
        distance_m: 0,
    };
    let mut slots = Slots {
        unknown: true,
        local_maintenance: Some(kmh(40)),
        operator: Some(kmh(50)),
        plans: BTreeMap::from([("p".into(), claim)]),
        algorithm: Some(kmh(70)),
        local_fallback: Some(kmh(80)),
    };
    assert_eq!(slots.resolve(), Some(kmh(40)));
    slots.local_maintenance = None;
    assert_eq!(slots.resolve(), Some(kmh(50)));
    slots.operator = None;
    assert_eq!(slots.resolve(), Some(kmh(60)));
    slots.plans.clear();
    assert_eq!(slots.resolve(), Some(kmh(70)));
    slots.algorithm = None;
    assert_eq!(slots.resolve(), Some(kmh(80)));
    slots.local_fallback = None;
    assert_eq!(slots.resolve(), Some(blank()));
    slots.unknown = false;
    assert_eq!(slots.resolve(), None);
}

#[test]
fn the_centre_cannot_write_the_cabinets_slots() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    for source in [SourceClass::LocalMaintenance, SourceClass::LocalFallback] {
        let ack = agent.on_command(WALL, &centre.command("s1", source, None, Some(kmh(50))));
        assert_eq!(ack.result(), AckResult::Malformed);
    }
    let mut anonymous = centre.plan("s1", "p", Some(kmh(50)));
    anonymous.plan = None;
    assert_eq!(
        agent.on_command(WALL, &anonymous).result(),
        AckResult::Malformed
    );
    assert_eq!(bench.showing("s1"), kmh(100));
}

#[test]
fn inv_14_a_refused_frame_is_reported_against_its_plan_and_leaves_no_claim() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.plan("m1", "p1", Some(text("SLOW"))));
    bench.refuse(&text("QUEUE"));
    let queue = centre.ranked_plan("m1", "p2", 9, 0, Some(text("QUEUE")));
    let ack = agent.on_command(WALL, &queue);
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert_eq!(ack.plan_id, "p2");
    assert_eq!(bench.showing("m1"), text("SLOW"));
    assert_eq!(agent.slots("m1").unwrap().plans.len(), 1);
    // A restart does not bring the claim back.
    bench.accept_everything();
    drop(agent);
    let agent = bench.start(0);
    assert_eq!(bench.showing("m1"), text("SLOW"));
    assert_eq!(agent.slots("m1").unwrap().plans.len(), 1);
}

#[test]
fn a_release_stands_even_if_the_controller_refuses_what_is_left() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.operator("s1", Some(kmh(50))));
    bench.refuse(&kmh(100));
    let ack = agent.on_command(WALL, &centre.operator("s1", None));
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert_eq!(bench.showing("s1"), kmh(50));
    // Still refused, then accepted.
    agent.on_tick(at(1_000));
    assert_eq!(agent.output("s1"), Some(&kmh(50)));
    bench.accept_everything();
    agent.on_tick(at(2_000));
    assert_eq!(bench.showing("s1"), kmh(100));
    assert_eq!(agent.output("s1"), Some(&kmh(100)));
}

/// The refusal of a release must also survive a restart without undoing the release.
#[test]
fn a_release_that_was_refused_survives_a_restart() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.operator("s1", Some(kmh(50))));
    bench.refuse(&kmh(100));
    let release = centre.operator("s1", None);
    let ack = agent.on_command(WALL, &release);
    drop(agent);
    let mut agent = bench.start(0);
    assert_eq!(agent.output("s1"), Some(&kmh(50)));
    assert_eq!(agent.on_command(WALL, &release), ack);
    bench.accept_everything();
    agent.on_tick(at(1_000));
    assert_eq!(bench.showing("s1"), kmh(100));
}

/// INV-15: the disk was behind, so it names a value that the sign has given up since. The sign refuses
/// that value at the restart, and has to be asked for it again.
#[test]
fn inv_15_a_saved_value_refused_at_the_restart_is_asked_for_again() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    // This also saves what the other sign shows by now.
    let closed = lane(LaneState::Closed);
    apply(&mut agent, &centre.plan("l1", "p", Some(closed)));
    bench.0.borrow_mut().disk_full = true;
    for second in 0..=HOLD / 1_000 {
        agent.on_tick(at(second * 1_000));
    }
    assert_eq!(bench.showing("s1"), blank());
    drop(agent);
    bench.refuse(&kmh(60));
    let mut agent = bench.start(0);
    // It does not claim what it cannot know.
    assert_eq!(agent.output("s1"), None);
    bench.accept_everything();
    agent.on_tick(at(1_000));
    assert_eq!(bench.showing("s1"), kmh(60));
    assert_eq!(agent.output("s1"), Some(&kmh(60)));
}

#[test]
fn maintenance_is_kept_over_a_restart_and_not_taken_if_it_cannot_be_saved() {
    let bench = Bench::settled();
    let mut agent = bench.start(0);
    let s1 = DeviceId::new("s1");
    bench.0.borrow_mut().disk_full = true;
    assert!(matches!(
        agent.set_maintenance(&s1, Some(kmh(50))),
        Err(MaintenanceError::Store(_))
    ));
    assert_eq!(bench.showing("s1"), kmh(100));
    bench.0.borrow_mut().disk_full = false;
    agent.set_maintenance(&s1, Some(kmh(50))).unwrap();
    assert_eq!(
        agent.set_maintenance(&s1, Some(text("no"))),
        Err(MaintenanceError::Unsuitable)
    );
    drop(agent);
    let changes = bench.changes();
    let agent = bench.start(0);
    assert_eq!(agent.output("s1"), Some(&kmh(50)));
    assert_eq!(bench.changes(), changes);
}

#[test]
fn inv_16_loss_of_both_sites() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into(), true);
    agent.on_connect(at(0), "b".into(), true);
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(80))));
    apply(
        &mut agent,
        &centre.plan("l1", "p", Some(lane(LaneState::Closed))),
    );
    apply(&mut agent, &centre.operator("m1", Some(text("FOG"))));
    agent
        .set_maintenance(&"m1".into(), Some(text("TEST")))
        .unwrap();

    // One site is enough, for ever.
    agent.on_disconnect(at(1_000), &"a".into());
    assert_eq!(agent.on_tick(at(1_000 + 2 * HOLD)), []);
    // The clock starts when the last one goes, and is not restarted by a second message.
    let gone = 200_000;
    agent.on_disconnect(at(gone), &"b".into());
    agent.on_disconnect(at(gone + 500), &"b".into());
    assert_eq!(agent.on_tick(at(gone + ALGORITHM_TIMEOUT - 1)), []);
    assert_eq!(bench.showing("s1"), kmh(80));
    assert_eq!(
        agent.on_tick(at(gone + ALGORITHM_TIMEOUT)),
        [AgentEvent::AlgorithmTimedOut]
    );
    assert_eq!(bench.showing("s1"), kmh(90));
    // Plans and operator overrides stay longer.
    assert_eq!(agent.on_tick(at(gone + HOLD - 1)), []);
    assert_eq!(bench.showing("l1"), lane(LaneState::Closed));
    assert_eq!(agent.on_tick(at(gone + HOLD)), [AgentEvent::HoldExpired]);
    assert_eq!(bench.showing("s1"), blank());
    assert_eq!(bench.showing("l1"), blank());
    // What somebody set at the cabinet is not the centre's to lose.
    assert_eq!(bench.showing("m1"), text("TEST"));
    agent.set_maintenance(&"m1".into(), None).unwrap();
    assert_eq!(bench.showing("m1"), blank());
    // Once each.
    assert_eq!(agent.on_tick(at(gone + 2 * HOLD)), []);
}

/// Spec 020, AC2: the holds of ADR 0016 end together, and the fallback of s1 is not seen.
#[test]
fn inv_16_33_two_holds_that_end_together_blank_the_sign_at_once() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start_with(0, HOLD);
    agent.on_connect(at(0), "a".into(), true);
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(80))));
    agent.on_disconnect(at(0), &"a".into());
    assert_eq!(agent.on_tick(at(HOLD - 1)), []);
    assert_eq!(bench.showing("s1"), kmh(80));
    let changes = bench.changes();
    let events = [AgentEvent::AlgorithmTimedOut, AgentEvent::HoldExpired];
    assert_eq!(agent.on_tick(at(HOLD)), events);
    let of_s1 = |change: &&(DeviceId, OutputValue)| change.0 == "s1".into();
    let shown: Vec<_> = bench.0.borrow().changes[changes..]
        .iter()
        .filter(of_s1)
        .map(|(_, value)| value.clone())
        .collect();
    assert_eq!(shown, [blank()]);
}

/// ADR 0013, case 2: a sign that shows its default says that all is well, and nobody knows that.
#[test]
fn inv_16_33_signs_are_blank_after_the_hold_until_a_site_knows_better() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into(), true);
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    assert_eq!(bench.showing("l1"), lane(LaneState::Open));
    agent.on_disconnect(at(0), &"a".into());
    let changes = bench.changes();
    assert!(agent.on_tick(at(HOLD)).contains(&AgentEvent::HoldExpired));
    // Those that nothing was asked of as well, and none by way of its default.
    for (device, value) in &bench.0.borrow().changes[changes..] {
        assert!(value.is_blank(), "{device} {value:?}");
    }
    let blank_now = |bench: &Bench| DEVICES.map(|device| bench.showing(device).is_blank());
    assert_eq!(blank_now(&bench), [true; 3]);
    // A restart remembers it, and a site that comes back does not change it by itself.
    drop(agent);
    let mut agent = bench.start(HOLD + 1_000);
    agent.on_connect(at(HOLD + 1_000), "b".into(), true);
    agent.on_tick(at(HOLD + 2_000));
    assert_eq!(blank_now(&bench), [true; 3]);
    let report = agent.take_report(at(HOLD + 2_000)).unwrap();
    assert!(
        report
            .devices
            .iter()
            .all(|d| d.slots.as_ref().unwrap().unknown)
    );
    // Whatever is wanted shows, and does not settle what is under it.
    apply(&mut agent, &centre.operator("s1", Some(kmh(70))));
    assert_eq!(bench.showing("s1"), kmh(70));
    apply(&mut agent, &centre.operator("s1", None));
    assert_eq!(bench.showing("s1"), blank());
    apply(&mut agent, &centre.show_default("s1"));
    assert_eq!(bench.showing("s1"), kmh(100));
    assert_eq!(blank_now(&bench), [false, true, true]);
    drop(agent);
    bench.start(HOLD + 3_000);
    assert_eq!(blank_now(&bench), [false, true, true]);
}

/// ADR 0013, case 3.
#[test]
fn inv_33_a_field_processor_with_nothing_saved_starts_blank() {
    let (bench, mut centre) = (Bench::default(), Centre::default());
    let mut agent = bench.start(0);
    let blanks = DEVICES.map(|device| (device.into(), blank()));
    let mut shown = bench.0.borrow().changes.clone();
    shown.sort_by_key(|(device, _)| DEVICES.iter().position(|d| *device == DeviceId::new(*d)));
    assert_eq!(shown, blanks);
    agent.on_connect(at(0), "a".into(), true);
    apply(&mut agent, &centre.show_default("s1"));
    apply(
        &mut agent,
        &centre.plan("l1", "p", Some(lane(LaneState::Closed))),
    );
    assert_eq!(bench.showing("s1"), kmh(100));
    assert_eq!(bench.showing("l1"), lane(LaneState::Closed));
    assert_eq!(bench.showing("m1"), blank());
}

/// ADR 0013, case 1: a sign that was dark when the plan was made lights up again.
#[test]
fn inv_33_a_dark_sign_takes_blank_and_never_shows_its_default() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    for value in [blank(), kmh(100)] {
        bench.refuse(&value);
    }
    let ack = agent.on_command(WALL, &centre.plan("s1", "p", Some(blank())));
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    let changes = bench.changes();
    // Also if it lights up after a restart.
    drop(agent);
    let mut agent = bench.start(1_000);
    bench.accept_everything();
    agent.on_tick(at(2_000));
    agent.on_tick(at(3_000));
    assert_eq!(
        bench.0.borrow().changes[changes..],
        [("s1".into(), blank())]
    );
    // Any plan that knows the sign wins, whatever its rank and whichever came first.
    apply(
        &mut agent,
        &centre.ranked_plan("s1", "q", 0, 9_000, Some(kmh(80))),
    );
    assert_eq!(bench.showing("s1"), kmh(80));
    apply(
        &mut agent,
        &centre.ranked_plan("s1", "a", 9, 0, Some(blank())),
    );
    assert_eq!(bench.showing("s1"), kmh(80));
    for plan in ["q", "a"] {
        apply(&mut agent, &centre.plan("s1", plan, None));
        assert_eq!(bench.showing("s1"), blank());
    }
    apply(&mut agent, &centre.plan("s1", "p", None));
    assert_eq!(bench.showing("s1"), kmh(100));
}

/// A site of the release before would never say that the defaults may show.
#[test]
fn inv_29_33_a_site_of_the_previous_release_leaves_no_sign_blank() {
    let bench = Bench::default();
    let mut agent = bench.start(0);
    assert_eq!(bench.showing("s1"), blank());
    agent.on_connect(at(0), "a".into(), false);
    assert_eq!(bench.showing("s1"), kmh(100));
    drop(agent);
    bench.start(1_000);
    assert_eq!(bench.showing("s1"), kmh(100));
}

#[test]
fn inv_16_a_site_that_returns_in_time_changes_nothing() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into(), true);
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(80))));
    let changes = bench.changes();
    agent.on_disconnect(at(0), &"a".into());
    agent.on_tick(at(HOLD - 1));
    agent.on_connect(at(HOLD - 1), "a".into(), true);
    assert_eq!(agent.on_tick(at(HOLD * 3)), []);
    assert_eq!(bench.changes(), changes);
    // The algorithm lost its slot. Its next command puts it back and ends the stand-in.
    assert_eq!(agent.slots("s1").unwrap().local_fallback, Some(kmh(90)));
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(80))));
    assert_eq!(agent.slots("s1").unwrap().local_fallback, None);
}

/// The hold runs out while the disk is full. The claims must still not come back.
#[test]
fn inv_16_expiry_is_saved_as_soon_as_the_disk_works() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.operator("s1", Some(kmh(50))));
    bench.0.borrow_mut().disk_full = true;
    agent.on_tick(at(HOLD));
    assert_eq!(bench.showing("s1"), blank());
    bench.0.borrow_mut().disk_full = false;
    agent.on_tick(at(HOLD + 1_000));
    drop(agent);
    bench.start(HOLD + 2_000);
    assert_eq!(bench.showing("s1"), blank());
}

fn reported(report: &StateReport) -> Vec<&str> {
    report
        .devices
        .iter()
        .map(|d| d.device_id.as_str())
        .collect()
}

#[test]
fn inv_21_reports_say_what_is_shown_and_why() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    // Nobody is there to report to.
    assert_eq!(agent.take_report(at(0)), None);
    agent.on_connect(at(0), "a".into(), true);
    let first = agent.take_report(at(0)).unwrap();
    assert!(first.snapshot);
    assert_eq!(reported(&first), ["l1", "m1", "s1"]);
    assert_eq!(agent.take_report(at(0)), None);

    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    agent.set_maintenance(&"s1".into(), Some(kmh(50))).unwrap();
    let second = agent.take_report(at(10)).unwrap();
    assert!(!second.snapshot);
    assert!(second.revision > first.revision);
    assert_eq!(reported(&second), ["s1"]);
    let device = &second.devices[0];
    assert_eq!(device.output, Some(kmh(50)));
    let slots = device.slots.as_ref().unwrap();
    assert_eq!(slots.local_maintenance, Some(kmh(50)));
    assert_eq!(slots.plans[0].claim.as_ref().unwrap().plan_id, "p");

    // A sign that goes dark is reported without being asked.
    bench.0.borrow_mut().dark = true;
    agent.on_tick(at(1_000));
    let third = agent.take_report(at(1_000)).unwrap();
    assert!(third.devices.iter().all(|d| d.faulty));

    // Everything again every 5 s, and on every connection.
    assert_eq!(agent.take_report(at(4_999)), None);
    assert!(agent.take_report(at(5_000)).unwrap().snapshot);
    agent.on_connect(at(5_001), "b".into(), true);
    assert!(agent.take_report(at(5_001)).unwrap().snapshot);

    // Report order survives a restart.
    let last = agent.take_report(at(10_001)).unwrap().revision;
    drop(agent);
    let mut agent = bench.start(11_000);
    agent.on_connect(at(11_000), "a".into(), true);
    apply(&mut agent, &centre.operator("s1", Some(kmh(70))));
    assert!(agent.take_report(at(11_000)).unwrap().revision > last);
}

/// Who a step in the random tests writes for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Writer {
    Maintenance,
    Operator,
    Plan(u8),
    Algorithm,
}

#[derive(Clone, Debug)]
enum Step {
    Write {
        device: usize,
        writer: Writer,
        value: Option<u32>,
    },
    Restart,
}

const DEVICES: [&str; 3] = ["s1", "l1", "m1"];
const LANES: [LaneState; 4] = [
    LaneState::Open,
    LaneState::Closed,
    LaneState::MergeLeft,
    LaneState::MergeRight,
];

/// The value number `n` for a device.
fn value(device: usize, n: u32) -> OutputValue {
    match device {
        0 => kmh(10 * (n + 1)),
        1 => match n % 6 {
            n @ 4..6 => kmh(20 * n - 40),
            n => lane(LANES[n as usize]),
        },
        _ => text(&format!("TEXT {n}")),
    }
}

/// Priority and distance of plan number `n`. Several are equal on purpose.
fn rank(n: u8) -> (u32, u32) {
    (u32::from(n / 4), u32::from(n / 2 % 2) * 100)
}

fn writer() -> impl Strategy<Value = Writer> {
    prop_oneof![
        1 => Just(Writer::Maintenance),
        1 => Just(Writer::Operator),
        6 => (0..8u8).prop_map(Writer::Plan),
        1 => Just(Writer::Algorithm),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        12 => (0..3usize, writer(), prop::option::weighted(0.6, 0..6u32))
            .prop_map(|(device, writer, value)| Step::Write { device, writer, value }),
        1 => Just(Step::Restart),
    ]
}

type Wants = BTreeMap<(usize, Writer), u32>;

/// Reads ADR 0006 and ADR 0012 off the page: what a device should show, given who wants what.
fn reference(wants: &Wants, device: usize) -> OutputValue {
    let single = |writer| wants.get(&(device, writer)).map(|n| value(device, *n));
    let default = [kmh(100), lane(LaneState::Open), text("")][device].clone();
    if let Some(value) = single(Writer::Maintenance).or(single(Writer::Operator)) {
        return value;
    }
    // Every plan with a claim, best first by rank: priority, then nearness, then ID.
    let mut plans: Vec<(u8, u32)> = (0..8)
        .filter_map(|p| Some((p, *wants.get(&(device, Writer::Plan(p)))?)))
        .collect();
    plans.sort_by(|(a, _), (b, _)| {
        let ((pa, da), (pb, db)) = (rank(*a), rank(*b));
        pb.cmp(&pa).then(da.cmp(&db)).then(a.cmp(b))
    });
    let Some(&(_, best)) = plans.first() else {
        return single(Writer::Algorithm).unwrap_or(default);
    };
    match device {
        0 => kmh(plans.iter().map(|(_, n)| 10 * (n + 1)).min().unwrap()),
        1 => {
            // ADR 0018: closed, the arrow of the best plan, the lowest speed, open.
            let wanted: Vec<_> = plans.iter().map(|(_, n)| value(1, *n)).collect();
            let arrows = [LaneState::MergeLeft, LaneState::MergeRight].map(lane);
            let order = [
                wanted.iter().find(|v| **v == lane(LaneState::Closed)),
                wanted.iter().find(|v| arrows.contains(v)),
                wanted.iter().find(|v| **v == kmh(40)),
                wanted.iter().find(|v| **v == kmh(60)),
            ];
            let first = order.into_iter().flatten().next();
            first.cloned().unwrap_or(lane(LaneState::Open))
        }
        _ => value(2, best),
    }
}

fn write(
    agent: &mut Agent<Bench, Bench>,
    centre: &mut Centre,
    device: usize,
    writer: Writer,
    wanted: Option<OutputValue>,
) {
    let name = DEVICES[device];
    let command = match writer {
        Writer::Maintenance => return agent.set_maintenance(&name.into(), wanted).unwrap(),
        Writer::Operator => centre.operator(name, wanted),
        Writer::Algorithm => centre.algorithm(name, wanted),
        Writer::Plan(p) => {
            let (priority, distance) = rank(p);
            centre.ranked_plan(name, &format!("p{p}"), priority, distance, wanted)
        }
    };
    apply(agent, &command);
}

proptest! {
    /// INV-10, INV-11, INV-12, INV-15 and INV-31: after any writes, releases and restarts,
    /// every sign shows what a reference works out from the claims that remain.
    #[test]
    fn inv_10_11_12_15_31_match_the_reference(steps in prop::collection::vec(step(), 0..60)) {
        let (bench, mut centre) = (Bench::settled(), Centre::default());
        let mut agent = bench.start(0);
        let mut wants = Wants::new();
        for step in steps {
            match step {
                Step::Restart => {
                    drop(agent);
                    let changes = bench.changes();
                    agent = bench.start(0);
                    prop_assert_eq!(bench.changes(), changes);
                }
                Step::Write { device, writer, value: n } => {
                    match n {
                        Some(n) => wants.insert((device, writer), n),
                        None => wants.remove(&(device, writer)),
                    };
                    write(&mut agent, &mut centre, device, writer, n.map(|n| value(device, n)));
                }
            }
            for (device, name) in DEVICES.iter().enumerate() {
                prop_assert_eq!(bench.showing(name), reference(&wants, device));
            }
        }
    }

    /// INV-11 and INV-31: the same claims in any order give the same display.
    #[test]
    fn inv_11_31_arrival_order_does_not_matter(
        (claims, shuffled) in prop::collection::btree_map((0..3usize, writer()), 0..6u32, 0..12)
            .prop_map(|m| m.into_iter().collect::<Vec<_>>())
            .prop_flat_map(|claims| (Just(claims.clone()), Just(claims).prop_shuffle()))
    ) {
        let shown = [claims, shuffled].map(|claims| {
            let (bench, mut centre) = (Bench::settled(), Centre::default());
            let mut agent = bench.start(0);
            for ((device, writer), n) in claims {
                write(&mut agent, &mut centre, device, writer, Some(value(device, n)));
            }
            DEVICES.map(|d| bench.showing(d))
        });
        prop_assert_eq!(&shown[0], &shown[1]);
    }
}

/// ADR 0018: a plan that slows traffic down never opens a lane that another one has closed.
#[test]
fn inv_11_12_a_speed_never_opens_a_closed_lane() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    let mut plan = |plan: &str, value| {
        apply(&mut agent, &centre.plan("l1", plan, value));
        bench.showing("l1")
    };
    let (closed, arrow) = (lane(LaneState::Closed), lane(LaneState::MergeRight));
    assert_eq!(plan("a", Some(closed.clone())), closed);
    assert_eq!(plan("b", Some(kmh(40))), closed);
    assert_eq!(plan("c", Some(arrow.clone())), closed);
    assert_eq!(plan("a", None), arrow);
    assert_eq!(plan("d", Some(kmh(60))), arrow);
    assert_eq!(plan("c", None), kmh(40));
    assert_eq!(plan("b", None), kmh(60));
    assert_eq!(plan("e", Some(lane(LaneState::Open))), kmh(60));
}

/// The controller refuses the plan's frame, but nobody can see that yet.
#[test]
fn inv_14_a_claim_that_was_hidden_is_reported_when_it_is_refused() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into(), true);
    apply(&mut agent, &centre.operator("m1", Some(text("FOG"))));
    apply(&mut agent, &centre.plan("m1", "p2", Some(text("QUEUE"))));
    let refusal = |agent: &mut Agent<Bench, Bench>, now| {
        let report = agent.take_report(at(now))?;
        let device = report.devices.into_iter().find(|d| d.device_id == "m1");
        device?.refusal
    };
    assert_eq!(refusal(&mut agent, 0), None);
    bench.refuse(&text("QUEUE"));
    let release = centre.operator("m1", None);
    let ack = agent.on_command(WALL, &release);
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    let refused = refusal(&mut agent, 10).unwrap();
    assert_eq!(refused.plan_id, "p2");
    assert!(refused.reason.ends_with("bad frame"));
    assert_eq!(refused.value, Some(text("QUEUE")));
    // After a restart too.
    drop(agent);
    let mut agent = bench.start(1_000);
    agent.on_connect(at(1_000), "a".into(), true);
    assert_eq!(refusal(&mut agent, 1_000), Some(refused));
    // Until the controller takes it. That is reported at once.
    bench.accept_everything();
    agent.on_tick(at(2_000));
    let report = agent.take_report(at(2_000)).unwrap();
    assert!(!report.snapshot);
    assert_eq!(reported(&report), ["m1"]);
    assert_eq!(report.devices[0].refusal, None);
    assert_eq!(report.devices[0].output, Some(text("QUEUE")));
}

#[test]
fn inv_21_every_report_can_be_told_from_an_older_one() {
    let bench = Bench::settled();
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into(), true);
    let version = |report: &StateReport| (report.revision, report.serial);
    let first = agent.take_report(at(0)).unwrap();
    bench.0.borrow_mut().dark = true;
    agent.on_tick(at(1_000));
    let second = agent.take_report(at(1_000)).unwrap();
    assert!(version(&second) > version(&first));
    // The next process counts from one again, but has saved since.
    drop(agent);
    let mut agent = bench.start(2_000);
    agent.on_connect(at(2_000), "a".into(), true);
    let third = agent.take_report(at(2_000)).unwrap();
    assert!(version(&third) > version(&second));
}

#[test]
fn inv_16_giving_up_is_reported_as_soon_as_a_site_is_back() {
    for (alone, plans) in [(ALGORITHM_TIMEOUT, 1), (HOLD, 0)] {
        let (bench, mut centre) = (Bench::settled(), Centre::default());
        let mut agent = bench.start(0);
        agent.on_connect(at(0), "a".into(), true);
        apply(&mut agent, &centre.algorithm("s1", Some(kmh(70))));
        apply(&mut agent, &centre.plan("m1", "p1", Some(text("QUEUE"))));
        agent.take_report(at(0)).unwrap();
        agent.on_disconnect(at(0), &"a".into());
        agent.on_tick(at(alone));
        agent.on_connect(at(alone), "a".into(), true);
        // The snapshot on connecting has it, whatever else is due.
        let report = agent.take_report(at(alone)).unwrap();
        assert!(report.snapshot);
        let slots = |id: &str| {
            let device = report.devices.iter().find(|d| d.device_id == id);
            device.unwrap().slots.clone().unwrap()
        };
        assert_eq!(slots("s1").algorithm, None);
        assert_eq!(slots("m1").plans.len(), plans);
    }
}

#[test]
fn inv_15_29_an_upgrade_from_a_release_without_slots_changes_no_sign() {
    let old = |pending: Option<OutputValue>| AgentState {
        highest_epoch: 3,
        devices: vec![DeviceState {
            device_id: "s1".into(),
            applied_epoch: Some(3),
            applied_sequence: Some(1),
            output: Some(kmh(60)),
            pending_output: pending,
            ..DeviceState::default()
        }],
        ..AgentState::default()
    };
    for (pending, expected) in [(None, kmh(60)), (Some(kmh(80)), kmh(80))] {
        let bench = Bench::settled();
        bench.0.borrow_mut().disk = Some(old(pending).encode_to_vec().into());
        let agent = bench.start(0);
        assert_eq!(bench.showing("s1"), expected);
        assert_eq!(agent.slots("s1").unwrap().operator, Some(expected));
        // A device that was never commanded has no claim on it.
        assert_eq!(agent.slots("m1").unwrap().operator, None);
    }
}

/// The disk fails between the acceptance of a command and its refusal, and is still full at
/// the first restart.
#[test]
fn inv_12_a_command_stays_in_doubt_until_the_disk_knows_how_it_ended() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.plan("s1", "p1", Some(kmh(80))));
    let command = centre.plan("s1", "p1", Some(kmh(60)));
    bench.refuse(&kmh(60));
    bench.0.borrow_mut().saves_left = Some(1);
    let ack = agent.on_command(WALL, &command);
    assert_eq!(ack.result(), AckResult::StorageFailed);
    drop(agent);
    let mut agent = bench.start(1_000);
    assert_eq!(bench.showing("s1"), kmh(80));
    assert!(agent.unsaved() && agent.in_doubt(&command));
    agent.on_connect(at(1_000), "a".into(), true);
    assert!(agent.take_report(at(1_000)).unwrap().unsaved);
    let ack = agent.on_command(WALL, &command);
    assert_eq!(ack.result(), AckResult::StorageFailed);
    // Now it can be written down. From here on the answer is final.
    bench.0.borrow_mut().saves_left = None;
    agent.on_tick(at(2_000));
    assert!(!agent.take_report(at(7_000)).unwrap().unsaved);
    let ack = agent.on_command(WALL, &command);
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    bench.accept_everything();
    drop(agent);
    let mut agent = bench.start(3_000);
    assert_eq!(bench.showing("s1"), kmh(80));
    let ack = agent.on_command(WALL, &command);
    assert_eq!(ack.result(), AckResult::ControllerRejected);
}

#[test]
fn inv_01_an_epoch_that_could_not_be_saved_is_not_remembered() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    let command = centre.operator("s1", Some(kmh(60)));
    bench.0.borrow_mut().disk_full = true;
    let ack = agent.on_command(WALL, &command);
    assert_eq!(ack.result(), AckResult::StorageFailed);
    assert_eq!(agent.highest_epoch(), 0);
    bench.0.borrow_mut().disk_full = false;
    apply(&mut agent, &command);
}

/// Spec 007, AC9: a command that was acknowledged is not lost because the driver starts later
/// than the agent.
#[test]
fn inv_12_15_a_command_waits_for_a_driver_that_starts_late() {
    let restart = |sign_accepts: bool, restarts: u64| {
        let (bench, mut centre) = (Bench::settled(), Centre::default());
        let mut agent = bench.start(0);
        apply(&mut agent, &centre.operator("s1", Some(kmh(80))));
        let last = centre.operator("s1", Some(kmh(60)));
        apply(&mut agent, &last);
        // Nothing has been saved since the sign showed it, so the disk has it as pending.
        bench.0.borrow_mut().unreachable = true;
        for restart in 0..restarts {
            drop(agent);
            agent = bench.start(restart * 1_000);
            agent.on_tick(at(restart * 1_000 + 500));
            // The agent does not know how that command ended, and does not pretend to.
            let ack = agent.on_command(WALL, &last);
            assert_eq!(ack.result(), AckResult::StorageFailed);
            assert_eq!(bench.showing("s1"), kmh(60));
        }
        let changes = bench.changes();
        bench.0.borrow_mut().unreachable = false;
        if !sign_accepts {
            bench.refuse(&kmh(60));
        }
        agent.on_tick(at(10_000));
        (bench, agent, last, changes)
    };
    for restarts in [1, 2] {
        let (bench, mut agent, last, changes) = restart(true, restarts);
        assert_eq!((bench.showing("s1"), bench.changes()), (kmh(60), changes));
        assert_eq!(agent.slots("s1").unwrap().operator, Some(kmh(60)));
        let ack = agent.on_command(WALL, &last);
        assert_eq!(ack.result(), AckResult::AlreadyApplied);

        // Or it turns out that the controller refuses it.
        let (bench, mut agent, last, _) = restart(false, restarts);
        assert_eq!(bench.showing("s1"), kmh(80));
        assert_eq!(agent.slots("s1").unwrap().operator, Some(kmh(80)));
        let ack = agent.on_command(WALL, &last);
        assert_eq!(ack.result(), AckResult::ControllerRejected);
        // That is on the disk too.
        drop(agent);
        bench.accept_everything();
        let agent = bench.start(20_000);
        assert_eq!(agent.output("s1"), Some(&kmh(80)));
    }
}

/// INV-16 goes before a command that is not settled: what is given up does not come back.
#[test]
fn inv_16_an_unsettled_command_is_given_up_with_the_rest() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.operator("s1", Some(kmh(80))));
    apply(&mut agent, &centre.operator("s1", Some(kmh(60))));
    drop(agent);
    bench.0.borrow_mut().unreachable = true;
    let mut agent = bench.start(0);
    agent.on_tick(at(HOLD));
    bench.0.borrow_mut().unreachable = false;
    bench.refuse(&kmh(60));
    agent.on_tick(at(HOLD + 1_000));
    assert_eq!(agent.slots("s1").unwrap().operator, None);
    assert_eq!(bench.showing("s1"), blank());
}

/// Somebody at the cabinet goes before a command that is not settled.
#[test]
fn inv_10_maintenance_stands_whatever_becomes_of_an_unsettled_command() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.operator("s1", Some(kmh(60))));
    drop(agent);
    bench.0.borrow_mut().unreachable = true;
    let mut agent = bench.start(0);
    let set = agent.set_maintenance(&"s1".into(), Some(kmh(50)));
    assert!(set.is_err());
    bench.0.borrow_mut().unreachable = false;
    bench.refuse(&kmh(50));
    agent.on_tick(at(1_000));
    bench.accept_everything();
    agent.on_tick(at(2_000));
    assert_eq!(bench.showing("s1"), kmh(50));
}

/// Spec 015, AC2: a mistake at the cabinet does not take the sign from the centre.
#[test]
fn inv_10_12_what_the_sign_refuses_at_the_cabinet_changes_nothing() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let (mut agent, s1) = (bench.start(0), DeviceId::new("s1"));
    bench.refuse(&kmh(600));
    let mistake = |agent: &mut Agent<Bench, Bench>| {
        let set = agent.set_maintenance(&s1, Some(kmh(600)));
        assert!(matches!(set, Err(MaintenanceError::Controller(_))));
    };
    mistake(&mut agent);
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(40))));
    assert_eq!(bench.showing("s1"), kmh(40));
    // Nor from somebody who has set another value.
    agent.set_maintenance(&s1, Some(kmh(50))).unwrap();
    mistake(&mut agent);
    drop(agent);
    let mut agent = bench.start(1_000);
    agent.on_tick(at(1_000));
    assert_eq!(bench.showing("s1"), kmh(50));
    agent.set_maintenance(&s1, None).unwrap();
    assert_eq!(bench.showing("s1"), kmh(40));
}

/// The controller could not be asked at first, and then refuses. What the centre wants meanwhile
/// is taken, and is there afterwards.
#[test]
fn inv_12_14_a_command_is_not_blamed_for_what_the_cabinet_wants() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let (mut agent, s1) = (bench.start(0), DeviceId::new("s1"));
    bench.0.borrow_mut().unreachable = true;
    bench.refuse(&kmh(600));
    let set = agent.set_maintenance(&s1, Some(kmh(600)));
    assert!(matches!(set, Err(MaintenanceError::Controller(_))));
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(40))));
    bench.0.borrow_mut().unreachable = false;
    agent.on_tick(at(1_000));
    apply(&mut agent, &centre.plan("s1", "q", Some(kmh(60))));
    drop(agent);
    let mut agent = bench.start(2_000);
    apply(&mut agent, &centre.plan("s1", "q", None));
    // It is asked for, and refused, as long as nobody releases it.
    agent.set_maintenance(&s1, None).unwrap();
    assert_eq!(bench.showing("s1"), kmh(40));
}

/// The controller refuses what one plan wants. A command of another plan, with a value that is
/// not asked for as long as that one is stronger, is taken, and is there when the first has gone.
#[test]
fn inv_12_14_a_command_is_not_blamed_for_the_value_of_another_claim() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into(), true);
    apply(&mut agent, &centre.operator("s1", Some(kmh(80))));
    apply(&mut agent, &centre.plan("s1", "p1", Some(kmh(40))));
    bench.refuse(&kmh(40));
    let ack = agent.on_command(WALL, &centre.operator("s1", None));
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert_eq!(bench.showing("s1"), kmh(80));
    let ack = agent.on_command(WALL, &centre.plan("s1", "p2", Some(kmh(60))));
    assert_eq!(ack.result(), AckResult::Applied);
    // The refusal is still that of the first plan.
    let report = agent.take_report(at(10)).unwrap();
    let device = report.devices.iter().find(|d| d.device_id == "s1").unwrap();
    assert_eq!(device.refusal.as_ref().unwrap().plan_id, "p1");
    // After a restart too.
    drop(agent);
    let mut agent = bench.start(1_000);
    agent.on_connect(at(1_000), "a".into(), true);
    apply(&mut agent, &centre.plan("s1", "p1", None));
    assert_eq!(bench.showing("s1"), kmh(60));
    // One with the value that is refused is blamed for it.
    let ack = agent.on_command(WALL, &centre.plan("s1", "p3", Some(kmh(40))));
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert_eq!(bench.showing("s1"), kmh(60));
}

/// Spec 007, AC11: controllers that refuse are asked in turn, one a second, because each may
/// take its time to say no.
#[test]
fn refused_signs_are_asked_again_one_at_a_time() {
    let (bench, mut centre) = (Bench::settled(), Centre::default());
    let mut agent = bench.start(0);
    let closed = lane(LaneState::Closed);
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    apply(&mut agent, &centre.plan("l1", "p", Some(closed)));
    // What is left after a release is refused.
    bench.refuse(&kmh(100));
    bench.refuse(&lane(LaneState::Open));
    for device in ["s1", "l1"] {
        agent.on_command(WALL, &centre.plan(device, "p", None));
    }
    let refusals = bench.0.borrow().refusals;
    for second in 1..=6 {
        agent.on_tick(at(second * 1_000));
    }
    assert_eq!(bench.0.borrow().refusals, refusals + 6);
    // Both had their turn, and each comes back once it can.
    bench.accept_everything();
    agent.on_tick(at(7_000));
    assert_eq!(bench.showing("s1"), kmh(100));
    assert_eq!(bench.showing("l1"), lane(LaneState::Open));
}

/// Spec 015, A1.
mod over_restarts {
    use super::*;

    /// Runs an agent for so long without a site, and stops it. True if it has given up by then.
    fn run(bench: &Bench, from: u64, ms: u64) -> bool {
        let mut agent = bench.start(from);
        let events = (0..=ms / 100).flat_map(|n| agent.on_tick(at(from + n * 100)));
        let events: Vec<_> = events.collect();
        events.contains(&AgentEvent::HoldExpired)
    }

    fn with_a_plan() -> Bench {
        let (bench, mut centre) = (Bench::settled(), Centre::default());
        let mut agent = bench.start(0);
        agent.on_connect(at(0), "a".into(), true);
        agent.on_tick(at(0));
        apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
        agent.on_disconnect(at(0), &"a".into());
        bench
    }

    #[test]
    fn inv_16_an_agent_that_stops_again_and_again_gives_up_all_the_same() {
        // How long each run takes. One second passes before the next.
        for each in [100, 900, 1_500, 3_000, 7_900, 9_900, 25_000] {
            let bench = with_a_plan();
            let (mut now, mut ran) = (0, 0);
            while !run(&bench, now, each) {
                assert_eq!(bench.showing("s1"), kmh(60));
                now += each + 1_000;
                ran += each;
                // Each run counts for half at least, and it is over within 210 s.
                assert!(ran <= 2 * (HOLD + 10_000) + each, "each {each} ms");
                assert!(now <= 210_000, "each {each} ms");
            }
            assert_eq!(bench.showing("s1"), blank());
            assert!(now + each >= HOLD, "each {each} ms: gave up after {now} ms");
        }
    }

    #[test]
    fn inv_15_a_restart_leaves_time_to_find_a_site() {
        let bench = with_a_plan();
        assert!(!run(&bench, 0, 59_000));
        // It is due, but a site may be there.
        assert!(!run(&bench, 60_000, 9_900));
        let mut agent = bench.start(71_000);
        agent.on_connect(at(72_000), "a".into(), true);
        agent.on_tick(at(72_000));
        drop(agent);
        assert_eq!(bench.showing("s1"), kmh(60));
        // From then on it counts anew.
        assert!(!run(&bench, 80_000, 59_000));
    }

    /// Each outage counts from its own beginning, also in an agent that has started in one.
    #[test]
    fn inv_16_one_outage_does_not_count_for_the_next() {
        let bench = with_a_plan();
        assert!(!run(&bench, 0, 55_000));
        let mut agent = bench.start(56_000);
        let quiet = |agent: &mut Agent<Bench, Bench>, from: u64, ms: u64| {
            let mut events = (0..ms / 100).flat_map(|n| agent.on_tick(at(from + n * 100)));
            !events.any(|event| event == AgentEvent::HoldExpired)
        };
        assert!(quiet(&mut agent, 56_000, 9_000));
        // Both runs count.
        let both = agent.cut_off(at(65_000)).as_millis();
        assert!((55_000..=65_000).contains(&both), "{both}");
        agent.on_connect(at(65_000), "a".into(), true);
        assert!(agent.cut_off(at(65_000)).is_zero());
        agent.on_tick(at(65_000));
        agent.on_disconnect(at(66_000), &"a".into());
        assert_eq!(agent.cut_off(at(66_500)).as_millis(), 500);
        // The disk knows of the new one as soon as of the first.
        assert!(quiet(&mut agent, 66_000, 1_100));
        assert_eq!(saved(&bench), 1_000);
        assert!(quiet(&mut agent, 67_100, HOLD - 1_100));
        assert!(!quiet(&mut agent, 66_000 + HOLD, 100));
        assert_eq!(bench.showing("s1"), blank());
    }

    fn saved(bench: &Bench) -> u64 {
        let disk = bench.0.borrow().disk.clone().unwrap();
        AgentState::decode(disk).unwrap().cut_off_ms
    }

    /// A time without a site ends on the disk as well, though no command comes.
    #[test]
    fn a_connection_is_not_forgotten() {
        let bench = with_a_plan();
        let mut agent = bench.start(0);
        for ms in 0..500 {
            let events = agent.on_tick(at(ms * 100));
            assert!(!events.contains(&AgentEvent::HoldExpired));
        }
        assert!((44_900..50_000).contains(&saved(&bench)));
        agent.on_connect(at(50_000), "a".into(), true);
        agent.on_tick(at(50_000));
        assert_eq!(saved(&bench), 0);
        // It does not wear the disk out while a site is there.
        let writes = bench.0.borrow().disk.clone();
        for ms in 501..600 {
            agent.on_tick(at(ms * 100));
        }
        assert_eq!(bench.0.borrow().disk, writes);
    }
}
