//! ADR 0022: what a field processor may do with devices that others could drive too.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use caudalis_fp_agent::{
    Agent, AgentConfig, ControllerRejection, DeviceConfig, DeviceKind, MaintenanceError,
    SignDriver, StateStore, StoreError,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, Command, CommandAction, OutputValue, Slots, SourceClass};
use caudalis_proto::share::{Grant, HoldAnswer, HoldRequest, Holding, Term};
use caudalis_proto::{Bytes, DeviceId, Now, Timestamp, Uptime};

const WALL: Timestamp = Timestamp::from_millis(0);

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

fn at(seconds: u64) -> Uptime {
    Uptime::from_millis(seconds * 1_000)
}

#[derive(Default)]
struct Cabinet {
    showing: BTreeMap<DeviceId, OutputValue>,
    /// How often each sign was asked for something.
    asked: BTreeMap<DeviceId, u32>,
    /// Which devices the driver was told to attend to last.
    attended: BTreeMap<DeviceId, bool>,
    disk: Option<Bytes>,
    disk_full: bool,
}

#[derive(Clone, Default)]
struct Bench(Rc<RefCell<Cabinet>>);

impl SignDriver for Bench {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let mut cabinet = self.0.borrow_mut();
        *cabinet.asked.entry(device.clone()).or_default() += 1;
        cabinet.showing.insert(device.clone(), value.clone());
        Ok(())
    }

    fn healthy(&self, _: &DeviceId) -> bool {
        true
    }

    fn attend(&mut self, device: &DeviceId, held: bool) {
        self.0.borrow_mut().attended.insert(device.clone(), held);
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

type TestAgent = Agent<Bench, Bench>;

impl Bench {
    /// A field processor with the sign `own`, and `s1` and `s2` that others could drive too.
    fn start(&self, now: u64) -> TestAgent {
        let device = DeviceConfig {
            kind: DeviceKind::Speed,
            default: kmh(100),
            fallback: None,
        };
        let devices = ["own", "s1", "s2"].map(|id| (id.into(), device.clone()));
        let config = AgentConfig {
            id: "fp1".into(),
            devices: devices.into(),
            expiry_tolerance: Duration::ZERO,
            algorithm_timeout: Duration::from_secs(60),
            claim_hold: Duration::from_secs(60),
            snapshot_every: Duration::from_secs(5),
            shared: ["s1".into(), "s2".into()].into(),
            most: 64,
        };
        let started = Now {
            wall: WALL,
            uptime: at(now),
        };
        let boot = now + 1;
        let mut agent = Agent::start(config, self.clone(), self.clone(), boot, started).unwrap();
        agent.on_connect(at(now), "a".into(), true);
        agent
    }

    fn asked(&self, device: &str) -> u32 {
        self.0.borrow().asked.get(device).copied().unwrap_or(0)
    }

    fn showing(&self, device: &str) -> Option<OutputValue> {
        self.0.borrow().showing.get(device).cloned()
    }

    fn attended(&self, device: &str) -> Option<bool> {
        self.0.borrow().attended.get(device).copied()
    }
}

/// What the node in control says to a question.
fn answer(request: &HoldRequest, epoch: u64, grants: &[(&str, u64, Option<u32>)]) -> HoldAnswer {
    let grant = |(device, sequence, shows): &(&str, u64, Option<u32>)| Grant {
        holding: Some(Holding {
            device_id: (*device).to_owned(),
            term: Some(Term {
                epoch: 1,
                sequence: *sequence,
            }),
        }),
        slots: shows.map(|speed| Slots {
            operator: Some(kmh(speed)),
            ..Slots::default()
        }),
    };
    HoldAnswer {
        field_processor_id: request.field_processor_id.clone(),
        boot: request.boot,
        request: request.request,
        epoch,
        lasts_ms: 75_000,
        grants: grants.iter().map(grant).collect(),
    }
}

fn command(device: &str, sequence: u64, speed: u32) -> Command {
    Command {
        device_id: device.into(),
        epoch: Some(1),
        sequence: Some(sequence),
        expires_at_ms: Some(1_000_000),
        source_class: Some(SourceClass::Operator.into()),
        value: Some(kmh(speed)),
        action: CommandAction::Set.into(),
        plan: None,
    }
}

fn holds(agent: &TestAgent) -> BTreeSet<&'static str> {
    let devices = ["own", "s1", "s2"].into_iter();
    devices.filter(|id| agent.holds(&(*id).into())).collect()
}

/// It has `s1` under term 1.5, since second 1.
fn with_s1(bench: &Bench) -> TestAgent {
    let mut agent = bench.start(0);
    let request = agent.take_hold_request(at(0)).unwrap();
    agent.on_hold_answer(at(1), &answer(&request, 1, &[("s1", 5, Some(60))]));
    agent
}

#[test]
fn inv_08_it_touches_nothing_that_it_has_no_right_to() {
    let bench = Bench::default();
    let mut agent = bench.start(0);
    assert_eq!(holds(&agent), ["own"].into());
    let ack = agent.on_command(WALL, &command("s1", 9, 50));
    assert_eq!(ack.result(), AckResult::UnknownDevice);
    let set = agent.set_maintenance(&"s1".into(), Some(kmh(50)));
    assert!(matches!(set, Err(MaintenanceError::Away)));
    for second in 0..200 {
        agent.on_tick(at(second));
    }
    assert_eq!((bench.asked("s1"), bench.asked("s2")), (0, 0));
    // Nor does it say anything of them.
    let report = agent.take_report(at(200)).unwrap();
    let devices: Vec<_> = report.devices.iter().map(|d| &d.device_id).collect();
    assert_eq!(devices, ["own"]);
}

#[test]
fn inv_06_a_device_goes_on_where_it_was_and_older_commands_come_too_late() {
    let bench = Bench::default();
    let mut agent = with_s1(&bench);
    assert_eq!(holds(&agent), ["own", "s1"].into());
    assert_eq!(bench.showing("s1"), Some(kmh(60)));
    assert_eq!(bench.attended("s1"), Some(true));
    for (sequence, result) in [
        (4, AckResult::StaleSequence),
        (5, AckResult::AlreadyApplied),
        (6, AckResult::Applied),
    ] {
        let ack = agent.on_command(WALL, &command("s1", sequence, 30));
        assert_eq!(ack.result(), result, "{sequence}");
    }
    assert_eq!(bench.showing("s1"), Some(kmh(30)));
    // It is renewed, and stays as it is.
    let request = agent.take_hold_request(at(6)).unwrap();
    assert_eq!(request.held.len(), 1);
    agent.on_hold_answer(at(6), &answer(&request, 1, &[("s1", 5, None)]));
    assert_eq!(bench.showing("s1"), Some(kmh(30)));
}

#[test]
fn inv_16_the_right_runs_out_even_if_nobody_looked_at_the_clock() {
    let bench = Bench::default();
    let mut agent = with_s1(&bench);
    agent.on_tick(at(74));
    assert!(agent.holds(&"s1".into()));
    // The machine was frozen. What it does first is look at its rights.
    let asked = bench.asked("s1");
    agent.check_rights(at(75));
    let ack = agent.on_command(WALL, &command("s1", 9, 50));
    assert_eq!(ack.result(), AckResult::UnknownDevice);
    assert_eq!(bench.asked("s1"), asked);
    assert_eq!(bench.attended("s1"), Some(false));
}

#[test]
fn inv_05_no_late_answer_brings_a_right_back() {
    let bench = Bench::default();
    let mut agent = with_s1(&bench);
    let early = agent.take_hold_request(at(6)).unwrap();
    // It has let go. The site answered the question before it could know.
    let last = agent.take_hold_request(at(7)).unwrap();
    agent.on_hold_answer(at(7), &answer(&last, 1, &[]));
    assert_eq!(holds(&agent), ["own"].into());
    agent.on_hold_answer(at(8), &answer(&early, 1, &[("s1", 5, None)]));
    assert_eq!(holds(&agent), ["own"].into());
    let request = agent.take_hold_request(at(8)).unwrap();
    let gone = &request.let_go[0];
    assert_eq!(gone.holding.as_ref().unwrap().device_id, "s1");
    let slots = gone.report.as_ref().unwrap().slots.as_ref().unwrap();
    assert_eq!(slots.operator, Some(kmh(60)));
    // It says so until somebody has heard it.
    let again = agent.take_hold_request(at(9)).unwrap();
    assert_eq!(again.let_go.len(), 1);
    agent.on_hold_answer(at(9), &answer(&again, 1, &[]));
    assert!(agent.take_hold_request(at(14)).unwrap().let_go.is_empty());

    // An answer that was so long on its way that its right has run out.
    let bench = Bench::default();
    let mut agent = bench.start(0);
    let request = agent.take_hold_request(at(0)).unwrap();
    agent.on_hold_answer(at(75), &answer(&request, 1, &[("s1", 5, Some(60))]));
    assert_eq!((holds(&agent), bench.asked("s1")), (["own"].into(), 0));
}

#[test]
fn inv_05_only_the_newest_controller_counts() {
    let bench = Bench::default();
    let mut agent = with_s1(&bench);
    let request = agent.take_hold_request(at(6)).unwrap();
    agent.on_hold_answer(at(6), &answer(&request, 2, &[("s1", 5, None)]));
    assert_eq!(agent.highest_epoch(), 2);
    let request = agent.take_hold_request(at(11)).unwrap();
    agent.on_hold_answer(at(11), &answer(&request, 1, &[]));
    assert!(agent.holds(&"s1".into()), "the last controller has no say");
    let ack = agent.on_command(WALL, &command("s1", 9, 50));
    assert_eq!(ack.result(), AckResult::StaleEpoch);
}

#[test]
fn inv_15_a_restart_touches_nothing_until_the_right_is_there_again() {
    let bench = Bench::default();
    drop(with_s1(&bench));
    let asked = bench.asked("s1");
    let mut agent = bench.start(20);
    agent.on_tick(at(21));
    assert_eq!(bench.asked("s1"), asked);
    let request = agent.take_hold_request(at(21)).unwrap();
    assert_eq!((request.held.len(), request.idle.len()), (0, 1));
    agent.on_hold_answer(at(21), &answer(&request, 1, &[("s1", 5, None)]));
    assert_eq!(bench.showing("s1"), Some(kmh(60)));
    assert_eq!(agent.slots("s1").unwrap().operator, Some(kmh(60)));
}

#[test]
fn inv_15_what_cannot_be_saved_is_not_taken() {
    let bench = Bench::default();
    let mut agent = bench.start(0);
    let request = agent.take_hold_request(at(0)).unwrap();
    bench.0.borrow_mut().disk_full = true;
    agent.on_hold_answer(at(1), &answer(&request, 1, &[("s1", 5, Some(60))]));
    assert_eq!((holds(&agent), bench.asked("s1")), (["own"].into(), 0));
}

#[test]
fn it_asks_every_five_seconds_and_sooner_without_an_answer() {
    let bench = Bench::default();
    let mut agent = with_s1(&bench);
    for second in 1..6 {
        assert!(agent.take_hold_request(at(second)).is_none(), "{second}");
    }
    assert!(agent.take_hold_request(at(6)).is_some());
    assert!(agent.take_hold_request(at(7)).is_some());
    // With no site there is nobody to ask.
    agent.on_disconnect(at(7), &"a".into());
    assert!(agent.take_hold_request(at(9)).is_none());
}
