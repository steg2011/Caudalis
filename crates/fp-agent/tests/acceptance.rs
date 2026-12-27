//! Command acceptance at the field processor: INV-05, INV-06, INV-07, INV-09 and the part
//! of INV-15 that concerns commands.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use caudalis_fp_agent::{
    Agent, AgentConfig, ControllerRejection, DeviceConfig, DeviceKind, SignDriver, StateStore,
    StoreError,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, Command, LaneState, OutputValue, PlanClaim, Slot, SourceClass,
};
use caudalis_proto::{Bytes, DeviceId, Now, Timestamp};
use proptest::prelude::*;

/// Signs that show whatever they are told, except a speed of 13.
#[derive(Clone, Default)]
struct Signs(Rc<RefCell<BTreeMap<DeviceId, OutputValue>>>);

/// What happens to saves: they work, all fail, or fail after this many more.
#[derive(Clone, Copy, Default)]
enum Health {
    #[default]
    Good,
    FailsAfter(u32),
}

impl Signs {
    fn showing(&self, device: &str) -> Option<Value> {
        self.0.borrow().get(device).and_then(|v| v.value.clone())
    }
}

impl SignDriver for Signs {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        if value.value == Some(Value::SpeedKmh(13)) {
            return Err(ControllerRejection::Refused("no such speed".into()));
        }
        self.0.borrow_mut().insert(device.clone(), value.clone());
        Ok(())
    }

    fn healthy(&self, _: &DeviceId) -> bool {
        true
    }
}

#[derive(Clone, Default)]
struct Disk(Rc<RefCell<(Option<Bytes>, Health)>>);

impl Disk {
    fn set_broken(&self, broken: bool) {
        self.0.borrow_mut().1 = if broken {
            Health::FailsAfter(0)
        } else {
            Health::Good
        };
    }

    fn fail_after(&self, saves: u32) {
        self.0.borrow_mut().1 = Health::FailsAfter(saves);
    }
}

impl StateStore for Disk {
    fn load(&self) -> Result<Option<Bytes>, StoreError> {
        Ok(self.0.borrow().0.clone())
    }

    fn save(&mut self, state: Bytes) -> Result<(), StoreError> {
        let mut disk = self.0.borrow_mut();
        match &mut disk.1 {
            Health::Good => {}
            Health::FailsAfter(0) => return Err(StoreError("disk full".into())),
            Health::FailsAfter(left) => *left -= 1,
        }
        disk.0 = Some(state);
        Ok(())
    }
}

/// A device whose kind follows from its default display.
fn device(default: Value) -> DeviceConfig {
    let kind = match default {
        Value::SpeedKmh(_) => DeviceKind::Speed,
        Value::Lane(_) => DeviceKind::Lane,
        Value::Text(_) | Value::Blank(_) => DeviceKind::Message,
    };
    DeviceConfig {
        kind,
        default: default.into(),
        fallback: None,
    }
}

struct Bench {
    signs: Signs,
    disk: Disk,
}

impl Bench {
    /// Its field processor has run before.
    fn new() -> Self {
        let disk = Disk::default();
        disk.0.borrow_mut().0 = Some(common::settled(&["s1", "s2", "l1", "m1"]));
        let signs = Signs::default();
        Self { signs, disk }
    }

    fn start(&self) -> Agent<Signs, Disk> {
        self.start_with(|_| ())
    }

    fn start_with(&self, change: impl FnOnce(&mut AgentConfig)) -> Agent<Signs, Disk> {
        let mut config = AgentConfig {
            devices: BTreeMap::from([
                ("s1".into(), device(DEFAULT)),
                ("s2".into(), device(DEFAULT)),
                ("l1".into(), device(Value::Lane(LaneState::Open.into()))),
                ("m1".into(), device(Value::Text(String::new()))),
            ]),
            id: "fp1".into(),
            expiry_tolerance: Duration::ZERO,
            algorithm_timeout: Duration::from_secs(20),
            claim_hold: Duration::from_secs(60),
            snapshot_every: Duration::from_secs(5),
            shared: Default::default(),
            most: caudalis_fp_agent::MOST_DEVICES,
        };
        change(&mut config);
        Agent::start(
            config,
            self.signs.clone(),
            self.disk.clone(),
            1,
            Now::default(),
        )
        .unwrap()
    }
}

/// What a speed sign shows when nobody wants anything.
const DEFAULT: Value = Value::SpeedKmh(100);
const LATER: u64 = 1_000_000;

fn command(device: &str, epoch: u64, sequence: u64, expires_at: u64, value: Value) -> Command {
    Command {
        device_id: device.into(),
        epoch: Some(epoch),
        sequence: Some(sequence),
        expires_at_ms: Some(expires_at),
        source_class: Some(SourceClass::Operator.into()),
        value: Some(value.into()),
        ..Command::default()
    }
}

fn speed(epoch: u64, sequence: u64, kmh: u32) -> Command {
    command("s1", epoch, sequence, LATER, Value::SpeedKmh(kmh))
}

fn at(millis: u64) -> Timestamp {
    Timestamp::from_millis(millis)
}

#[test]
fn applies_to_each_kind_of_sign() {
    let bench = Bench::new();
    let mut agent = bench.start();
    let mut sequence = 0;
    for (device, value) in [
        ("s1", Value::SpeedKmh(80)),
        ("l1", Value::Lane(LaneState::Closed.into())),
        ("l1", Value::SpeedKmh(60)),
        ("m1", Value::Text("ACCIDENT AHEAD".into())),
    ] {
        sequence += 1;
        let ack = agent.on_command(at(0), &command(device, 1, sequence, LATER, value.clone()));
        assert_eq!(ack.result(), AckResult::Applied);
        assert_eq!(bench.signs.showing(device), Some(value));
    }
}

#[test]
fn inv_03_incomplete_command_is_refused() {
    let bench = Bench::new();
    let mut agent = bench.start();
    let ack = agent.on_command(
        at(0),
        &Command {
            epoch: None,
            ..speed(1, 1, 80)
        },
    );
    assert_eq!(ack.result(), AckResult::Malformed);
    assert!(ack.detail.contains("epoch"));
    assert_eq!(bench.signs.showing("s1"), Some(DEFAULT));
}

#[test]
fn value_must_suit_the_device() {
    let bench = Bench::new();
    let mut agent = bench.start();
    for value in [
        Value::Text("80".into()),
        Value::Lane(LaneState::Unspecified.into()),
        Value::Lane(42),
    ] {
        let ack = agent.on_command(at(0), &command("l1", 1, 1, LATER, value));
        assert_eq!(ack.result(), AckResult::Malformed);
    }
    // A lane-use sign has speeds too (ADR 0018), but a speed sign has no cross.
    for (device, value) in [
        ("s1", Value::Lane(LaneState::Closed.into())),
        ("m1", Value::SpeedKmh(80)),
    ] {
        let ack = agent.on_command(at(0), &command(device, 1, 1, LATER, value));
        assert_eq!(ack.result(), AckResult::Malformed);
    }
    let ack = agent.on_command(at(0), &command("nope", 1, 1, LATER, Value::SpeedKmh(80)));
    assert_eq!(ack.result(), AckResult::UnknownDevice);
}

#[test]
fn inv_05_lower_epoch_is_refused_for_every_device() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(5, 1, 80));
    // A different device, which has applied nothing yet.
    let ack = agent.on_command(at(0), &command("s2", 4, 99, LATER, Value::SpeedKmh(60)));
    assert_eq!(ack.result(), AckResult::StaleEpoch);
    assert_eq!(bench.signs.showing("s2"), Some(DEFAULT));
}

#[test]
fn inv_05_an_expired_command_still_raises_the_epoch() {
    let bench = Bench::new();
    let mut agent = bench.start();
    let expired = command("s1", 9, 1, 10, Value::SpeedKmh(60));
    assert_eq!(
        agent.on_command(at(20), &expired).result(),
        AckResult::Expired
    );
    assert_eq!(
        agent.on_command(at(20), &speed(8, 1, 80)).result(),
        AckResult::StaleEpoch
    );
    // The new epoch is on disk too.
    drop(agent);
    assert_eq!(bench.start().highest_epoch(), 9);
}

#[test]
fn inv_06_duplicate_and_stale_sequences() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(1, 1, 60));
    agent.on_command(at(0), &speed(1, 2, 80));
    assert_eq!(
        agent.on_command(at(0), &speed(1, 2, 80)).result(),
        AckResult::AlreadyApplied
    );
    // The late copy of an older "60" must not overwrite "80".
    assert_eq!(
        agent.on_command(at(0), &speed(1, 1, 60)).result(),
        AckResult::StaleSequence
    );
    assert_eq!(bench.signs.showing("s1"), Some(Value::SpeedKmh(80)));
    // The slower copy is a duplicate however late it is.
    assert_eq!(
        agent.on_command(at(LATER * 2), &speed(1, 2, 80)).result(),
        AckResult::AlreadyApplied
    );
}

#[test]
fn inv_06_sequence_restarts_in_a_new_epoch() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(1, 50, 60));
    assert_eq!(
        agent.on_command(at(0), &speed(2, 1, 80)).result(),
        AckResult::Applied
    );
}

#[test]
fn inv_07_expiry_boundary() {
    let bench = Bench::new();
    let mut agent = bench.start();
    let expires = |sequence| command("s1", 1, sequence, 10_000, Value::SpeedKmh(80));
    assert_eq!(
        agent.on_command(at(9_999), &expires(1)).result(),
        AckResult::Applied
    );
    assert_eq!(
        agent.on_command(at(10_000), &expires(2)).result(),
        AckResult::Expired
    );
}

#[test]
fn inv_15_restart_changes_no_display_and_keeps_the_fence() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(3, 7, 80));
    drop(agent);
    bench.signs.0.borrow_mut().clear();

    let mut agent = bench.start();
    assert_eq!(bench.signs.showing("s1"), Some(Value::SpeedKmh(80)));
    assert_eq!(
        agent.on_command(at(0), &speed(3, 6, 60)).result(),
        AckResult::StaleSequence
    );
    assert_eq!(
        agent.on_command(at(0), &speed(2, 9, 60)).result(),
        AckResult::StaleEpoch
    );
    assert_eq!(
        agent.on_command(at(0), &speed(3, 7, 80)).result(),
        AckResult::AlreadyApplied
    );
}

#[test]
fn refuses_to_act_when_it_cannot_save() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(1, 1, 80));
    bench.disk.set_broken(true);
    assert_eq!(
        agent.on_command(at(0), &speed(1, 2, 60)).result(),
        AckResult::StorageFailed
    );
    assert_eq!(bench.signs.showing("s1"), Some(Value::SpeedKmh(80)));
    // The sequence was not used up, so the same command works once the disk does.
    bench.disk.set_broken(false);
    assert_eq!(
        agent.on_command(at(0), &speed(1, 2, 60)).result(),
        AckResult::Applied
    );
}

#[test]
fn controller_rejection_keeps_the_frame_and_uses_the_sequence() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(1, 1, 80));
    let ack = agent.on_command(at(0), &speed(1, 2, 13));
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert!(ack.detail.contains("no such speed"));
    assert_eq!(agent.output("s1"), Some(&Value::SpeedKmh(80).into()));
    // The slower copy must not say "already applied": the core would believe it. The
    // refusal, and the value still on display, survive a restart.
    assert_eq!(agent.on_command(at(0), &speed(1, 2, 13)), ack);
    drop(agent);
    let mut agent = bench.start();
    assert_eq!(agent.output("s1"), Some(&Value::SpeedKmh(80).into()));
    assert_eq!(agent.on_command(at(0), &speed(1, 2, 13)), ack);
}

/// The disk fails between saving the command and saving the refusal, and the agent then
/// restarts. Until then nobody can say how it will end, so the core must hear neither
/// "refused" nor "already applied".
#[test]
fn a_refusal_that_could_not_be_saved_is_found_again_at_restart() {
    let bench = Bench::new();
    let mut agent = bench.start();
    agent.on_command(at(0), &speed(1, 1, 80));
    bench.disk.fail_after(1);
    let ack = agent.on_command(at(0), &speed(1, 2, 13));
    assert_eq!(ack.result(), AckResult::StorageFailed);
    assert_eq!(agent.on_command(at(0), &speed(1, 2, 13)), ack);
    drop(agent);
    // The controller lost power as well.
    bench.signs.0.borrow_mut().clear();
    bench.disk.set_broken(false);

    let mut agent = bench.start();
    assert_eq!(bench.signs.showing("s1"), Some(Value::SpeedKmh(80)));
    let ack = agent.on_command(at(0), &speed(1, 2, 13));
    assert_eq!(ack.result(), AckResult::ControllerRejected);
}

#[test]
fn inv_05_an_epoch_that_could_not_be_saved_is_not_answered_as_seen() {
    let bench = Bench::new();
    let mut agent = bench.start();
    bench.disk.set_broken(true);
    let expired = |sequence| command("s1", 9, sequence, 10, Value::SpeedKmh(60));
    let ack = agent.on_command(at(20), &expired(1));
    assert_eq!(ack.result(), AckResult::StorageFailed);
    // The disk recovers. The next command of that epoch saves it.
    bench.disk.set_broken(false);
    let ack = agent.on_command(at(20), &expired(2));
    assert_eq!(ack.result(), AckResult::Expired);
    drop(agent);
    let ack = bench.start().on_command(at(20), &speed(8, 1, 80));
    assert_eq!(ack.result(), AckResult::StaleEpoch);
}

#[test]
fn start_never_shows_a_saved_value_on_a_removed_or_replaced_device() {
    let bench = Bench::new();
    bench.start().on_command(at(0), &speed(1, 1, 80));
    bench.signs.0.borrow_mut().clear();
    drop(bench.start_with(|config| {
        config.devices.remove("s1");
    }));
    assert_eq!(bench.signs.showing("s1"), None);
    drop(bench.start_with(|config| {
        config
            .devices
            .insert("s1".into(), device(Value::Text(String::new())));
    }));
    // Nothing is known of the new one (INV-33).
    let blank = OutputValue::blank().value;
    assert_eq!(bench.signs.showing("s1"), blank);
}

#[test]
fn inv_07_tolerance_moves_the_boundary() {
    let bench = Bench::new();
    let mut agent = bench.start_with(|c| c.expiry_tolerance = Duration::from_millis(500));
    let expires = |sequence| command("s1", 1, sequence, 10_000, Value::SpeedKmh(80));
    let ack = agent.on_command(at(10_499), &expires(1));
    assert_eq!(ack.result(), AckResult::Applied);
    let ack = agent.on_command(at(10_500), &expires(2));
    assert_eq!(ack.result(), AckResult::Expired);
}

#[derive(Clone, Debug)]
enum Step {
    Deliver {
        device: &'static str,
        epoch: u64,
        sequence: u64,
        expires_at: u64,
        kmh: u32,
    },
    Wait(u64),
    Restart,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        8 => (prop_oneof![Just("s1"), Just("s2")], 0..4u64, 0..6u64, 0..60u64, 1..200u32).prop_map(
            |(device, epoch, sequence, expires_at, kmh)| Step::Deliver {
                device, epoch, sequence, expires_at, kmh: if kmh == 13 { 14 } else { kmh },
            }
        ),
        1 => (0..10u64).prop_map(Step::Wait),
        1 => Just(Step::Restart),
    ]
}

proptest! {
    /// Any interleaving of commands, duplicates, delays and restarts gives exactly what a
    /// direct reading of INV-05, INV-06 and INV-07 gives.
    #[test]
    fn inv_05_06_07_09_match_the_reference(steps in prop::collection::vec(step(), 0..80)) {
        let bench = Bench::new();
        let mut agent = bench.start();
        let mut now = 0;
        let mut highest = 0;
        let mut history: Vec<(&str, u64, u64, u32)> = Vec::new();

        for step in steps {
            match step {
                Step::Wait(millis) => now += millis,
                Step::Restart => {
                    drop(agent);
                    agent = bench.start();
                }
                Step::Deliver { device, epoch, sequence, expires_at, kmh } => {
                    highest = highest.max(epoch);
                    let last = history.iter().rev().find(|a| a.0 == device).map(|a| (a.1, a.2));
                    let expected = if epoch < highest {
                        AckResult::StaleEpoch
                    } else if last == Some((epoch, sequence)) {
                        AckResult::AlreadyApplied
                    } else if last.is_some_and(|last| (epoch, sequence) < last) {
                        AckResult::StaleSequence
                    } else if now >= expires_at {
                        AckResult::Expired
                    } else {
                        history.push((device, epoch, sequence, kmh));
                        AckResult::Applied
                    };
                    let sent = command(device, epoch, sequence, expires_at, Value::SpeedKmh(kmh));
                    prop_assert_eq!(agent.on_command(at(now), &sent).result(), expected);
                }
            }
            for device in ["s1", "s2"] {
                let shown = history.iter().rev().find(|a| a.0 == device);
                let shown = shown.map_or(DEFAULT, |a| Value::SpeedKmh(a.3));
                prop_assert_eq!(bench.signs.showing(device), Some(shown));
            }
        }
        // INV-09: epochs applied never go down.
        prop_assert!(history.is_sorted_by_key(|a| a.1));
    }
}

/// Spec 012, A7: history says who decided what a sign shows.
#[test]
fn what_a_sign_shows_comes_with_the_slot_that_decided_it() {
    let bench = Bench::new();
    let mut agent = bench.start();
    let showing = |agent: &Agent<Signs, Disk>| {
        let shown = agent.showing().find(|shown| shown.device_id == "s1");
        let shown = shown.unwrap();
        let value = shown.output.clone().and_then(|output| output.value);
        let slot = shown.slot();
        (value.unwrap(), slot, shown.plan_id, shown.sequence)
    };
    assert_eq!(
        showing(&agent),
        (DEFAULT, Slot::Unspecified, String::new(), 0)
    );
    let mut plan = speed(1, 1, 60);
    plan.source_class = Some(SourceClass::ResponsePlan.into());
    plan.plan = Some(PlanClaim {
        plan_id: "p1".into(),
        ..PlanClaim::default()
    });
    agent.on_command(at(0), &plan);
    let kmh = Value::SpeedKmh;
    assert_eq!(
        showing(&agent),
        (kmh(60), Slot::ResponsePlan, "p1".into(), 1)
    );
    agent.on_command(at(0), &speed(1, 2, 80));
    assert_eq!(showing(&agent), (kmh(80), Slot::Operator, String::new(), 2));
    // The controller refuses this, so the slot keeps what it had.
    agent.on_command(at(0), &speed(1, 3, 13));
    assert_eq!(showing(&agent), (kmh(80), Slot::Operator, String::new(), 3));
}
