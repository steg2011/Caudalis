//! Slots and claims at the field processor: INV-10, INV-11, INV-12, INV-14, INV-15, INV-16
//! and INV-31, and what the agent reports about them.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use caudalis_fp_agent::{
    Agent, AgentConfig, AgentEvent, ControllerRejection, DeviceConfig, DeviceKind,
    MaintenanceError, SignDriver, StateStore, StoreError,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, Command, CommandAction, LaneState, OutputValue, PlanClaim, SourceClass, StateReport,
};
use caudalis_proto::{Bytes, DeviceId, Timestamp, Uptime};
use proptest::prelude::*;

#[derive(Default)]
struct Cabinet {
    showing: BTreeMap<DeviceId, OutputValue>,
    /// Every change of display, in order.
    changes: Vec<(DeviceId, OutputValue)>,
    refuses: BTreeSet<OutputKey>,
    dark: bool,
    disk: Option<Bytes>,
    disk_full: bool,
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
        if cabinet.refuses.contains(&key(value)) {
            return Err(ControllerRejection("bad frame".into()));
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

fn text(text: &str) -> OutputValue {
    Value::Text(text.into()).into()
}

fn at(millis: u64) -> Uptime {
    Uptime::from_millis(millis)
}

/// No command here is ever late.
const WALL: Timestamp = Timestamp::from_millis(0);

impl Bench {
    fn start(&self, now: u64) -> Agent<Bench, Bench> {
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
            algorithm_timeout: Duration::from_millis(ALGORITHM_TIMEOUT),
            claim_hold: Duration::from_millis(HOLD),
            snapshot_every: Duration::from_secs(5),
        };
        Agent::start(config, self.clone(), self.clone(), at(now)).unwrap()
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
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

#[test]
fn the_centre_cannot_write_the_cabinets_slots() {
    let (bench, mut centre) = (Bench::default(), Centre::default());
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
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

#[test]
fn maintenance_is_kept_over_a_restart_and_not_taken_if_it_cannot_be_saved() {
    let bench = Bench::default();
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into());
    agent.on_connect(at(0), "b".into());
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
    assert_eq!(bench.showing("s1"), kmh(100));
    assert_eq!(bench.showing("l1"), lane(LaneState::Open));
    // What somebody set at the cabinet is not the centre's to lose.
    assert_eq!(bench.showing("m1"), text("TEST"));
    agent.set_maintenance(&"m1".into(), None).unwrap();
    assert_eq!(bench.showing("m1"), text(""));
    // Once each.
    assert_eq!(agent.on_tick(at(gone + 2 * HOLD)), []);
}

#[test]
fn inv_16_a_site_that_returns_in_time_changes_nothing() {
    let (bench, mut centre) = (Bench::default(), Centre::default());
    let mut agent = bench.start(0);
    agent.on_connect(at(0), "a".into());
    apply(&mut agent, &centre.plan("s1", "p", Some(kmh(60))));
    apply(&mut agent, &centre.algorithm("s1", Some(kmh(80))));
    let changes = bench.changes();
    agent.on_disconnect(at(0), &"a".into());
    agent.on_tick(at(HOLD - 1));
    agent.on_connect(at(HOLD - 1), "a".into());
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
    let mut agent = bench.start(0);
    apply(&mut agent, &centre.operator("s1", Some(kmh(50))));
    bench.0.borrow_mut().disk_full = true;
    agent.on_tick(at(HOLD));
    assert_eq!(bench.showing("s1"), kmh(100));
    bench.0.borrow_mut().disk_full = false;
    agent.on_tick(at(HOLD + 1_000));
    drop(agent);
    bench.start(HOLD + 2_000);
    assert_eq!(bench.showing("s1"), kmh(100));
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
    let (bench, mut centre) = (Bench::default(), Centre::default());
    let mut agent = bench.start(0);
    // Nobody is there to report to.
    assert_eq!(agent.take_report(at(0)), None);
    agent.on_connect(at(0), "a".into());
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
    agent.on_connect(at(5_001), "b".into());
    assert!(agent.take_report(at(5_001)).unwrap().snapshot);

    // Report order survives a restart.
    let last = agent.take_report(at(10_001)).unwrap().revision;
    drop(agent);
    let mut agent = bench.start(11_000);
    agent.on_connect(at(11_000), "a".into());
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
        1 => lane(LANES[n as usize % 4]),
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
            let states: Vec<_> = plans.iter().map(|(_, n)| LANES[*n as usize % 4]).collect();
            let arrow = states
                .iter()
                .find(|s| matches!(s, LaneState::MergeLeft | LaneState::MergeRight));
            if states.contains(&LaneState::Closed) {
                lane(LaneState::Closed)
            } else {
                lane(arrow.copied().unwrap_or(LaneState::Open))
            }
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
        let (bench, mut centre) = (Bench::default(), Centre::default());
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
            let (bench, mut centre) = (Bench::default(), Centre::default());
            let mut agent = bench.start(0);
            for ((device, writer), n) in claims {
                write(&mut agent, &mut centre, device, writer, Some(value(device, n)));
            }
            DEVICES.map(|d| bench.showing(d))
        });
        prop_assert_eq!(&shown[0], &shown[1]);
    }
}
