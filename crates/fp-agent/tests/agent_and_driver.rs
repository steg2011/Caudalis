//! Spec 007: the agent and its link to a driver process, together, with a driver that takes its
//! time over one request after another.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use caudalis_fp_agent::{
    Agent, AgentConfig, Answered, ControllerRejection, DeviceConfig, DeviceKind, DriverLink,
    DriverStep, SignDriver, StateStore, StoreError,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, Command, CommandAction, OutputValue, PlanClaim, SourceClass,
};
use caudalis_proto::plugin::{DriverStatus, Show, Shown, SignStatus};
use caudalis_proto::{Bytes, DeviceId, Now, Timestamp, Uptime};
use proptest::prelude::*;

const WALL: Timestamp = Timestamp::from_millis(0);
const DEFAULT: u32 = 120;

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

/// Everything but the agent.
struct Cabinet {
    now: u64,
    link: DriverLink,
    signs: BTreeMap<DeviceId, Option<OutputValue>>,
    /// Every change of a sign.
    changes: Vec<DeviceId>,
    /// How long a sign takes to change, if not 20 ms.
    takes: BTreeMap<DeviceId, u64>,
    /// What controllers refuse: everything, or a speed.
    refuses: BTreeSet<(DeviceId, Option<u32>)>,
    running: bool,
    queue: VecDeque<(DeviceId, Show)>,
    /// What the driver is doing, and until when.
    busy: Option<(u64, DeviceId, Show)>,
    done: (u64, u64),
    status_at: u64,
    answer: Option<Shown>,
    disk: Option<Bytes>,
    disk_full: bool,
}

impl Cabinet {
    fn now(&self) -> Uptime {
        Uptime::from_millis(self.now)
    }

    fn refuses(&self, device: &DeviceId, value: &OutputValue) -> bool {
        self.refuses.iter().any(|(refusing, what)| {
            refusing == device && what.is_none_or(|speed| kmh(speed) == *value)
        })
    }

    /// Ten milliseconds of the driver.
    fn step(&mut self) {
        self.now += 10;
        if !self.running {
            (self.busy, self.done) = (None, (0, 0));
            return self.queue.clear();
        }
        if let Some((_, device, show)) = self.busy.take_if(|(end, ..)| *end <= self.now) {
            let value = show.value.unwrap();
            let refused = self.refuses(&device, &value);
            if !refused {
                let before = self.signs.insert(device.clone(), Some(value.clone()));
                if before != Some(Some(value)) {
                    self.changes.push(device);
                }
            }
            self.done = (show.agent, show.request);
            let answer = Shown {
                request: show.request,
                agent: show.agent,
                refusal: if refused { "no" } else { "" }.into(),
            };
            match self.link.on_answer(self.now(), &answer) {
                Answered::Asked => self.answer = Some(answer),
                Answered::Correction(next) => self.queue.extend(next),
                Answered::Nothing => {}
            }
        }
        if self.busy.is_some() {
            return;
        }
        if let Some((device, show)) = self.queue.pop_front() {
            let same = self.signs[&device] == show.value;
            let takes = self.takes.get(&device).copied().unwrap_or(20);
            let end = self.now + if same { 0 } else { takes };
            self.busy = Some((end, device, show));
        } else if self.now >= self.status_at {
            self.status_at = self.now + 500;
            let signs = self.signs.iter().map(|(device, shows)| SignStatus {
                device_id: device.as_str().into(),
                shows: shows.clone(),
                healthy: !self.refuses.contains(&(device.clone(), None)),
            });
            let status = DriverStatus {
                agent: self.done.0,
                request: self.done.1,
                signs: signs.collect(),
            };
            let next = self.link.on_status(self.now(), &status);
            self.queue.extend(next);
        }
    }
}

#[derive(Clone)]
struct Bench(Rc<RefCell<Cabinet>>);

impl SignDriver for Bench {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let mut cabinet = self.0.borrow_mut();
        let now = cabinet.now();
        match cabinet.link.show(now, device, value) {
            DriverStep::Shown => Ok(()),
            DriverStep::Unreachable(why) => Err(ControllerRejection::Unreachable(why.into())),
            DriverStep::Ask(show, within) => {
                cabinet.answer = None;
                cabinet.queue.push_back((device.clone(), show));
                while cabinet.now() < now + within && cabinet.answer.is_none() {
                    cabinet.step();
                }
                let answer = cabinet.answer.take();
                cabinet.link.finish(value, answer.as_ref())
            }
        }
    }

    fn expect(&mut self, device: &DeviceId, value: &OutputValue) {
        self.0.borrow_mut().link.expect(device, value);
    }

    fn healthy(&self, device: &DeviceId) -> bool {
        let cabinet = self.0.borrow();
        cabinet.link.healthy(cabinet.now(), device)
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
    /// Its field processor has run before.
    fn new(names: &[&str]) -> Self {
        let signs = names.iter().map(|id| ((*id).into(), Some(kmh(DEFAULT))));
        Self(Rc::new(RefCell::new(Cabinet {
            now: 10_000,
            link: DriverLink::new(0, []),
            signs: signs.collect(),
            changes: Vec::new(),
            takes: BTreeMap::new(),
            refuses: BTreeSet::new(),
            running: true,
            queue: VecDeque::new(),
            busy: None,
            done: (0, 0),
            status_at: 0,
            answer: None,
            disk: Some(common::settled(names)),
            disk_full: false,
        })))
    }

    fn with<T>(&self, act: impl FnOnce(&mut Cabinet) -> T) -> T {
        act(&mut self.0.borrow_mut())
    }

    /// Starts an agent. It waits up to three seconds for the driver.
    fn start(&self, boot: u64) -> TestAgent {
        let now = self.with(|cabinet| {
            cabinet.link = DriverLink::new(boot, cabinet.signs.keys().cloned());
            for _ in 0..300 {
                if cabinet.link.up(cabinet.now()) {
                    break;
                }
                cabinet.step();
            }
            cabinet.now()
        });
        let device = DeviceConfig {
            kind: DeviceKind::Speed,
            default: kmh(DEFAULT),
            fallback: None,
        };
        let devices = self.with(|cabinet| cabinet.signs.keys().cloned().collect::<Vec<_>>());
        let config = AgentConfig {
            id: "fp1".into(),
            devices: devices.into_iter().map(|id| (id, device.clone())).collect(),
            expiry_tolerance: Duration::ZERO,
            algorithm_timeout: Duration::from_secs(1_000_000),
            claim_hold: Duration::from_secs(1_000_000),
            snapshot_every: Duration::from_secs(5),
            shared: Default::default(),
            most: caudalis_fp_agent::MOST_DEVICES,
        };
        let now = Now {
            wall: WALL,
            uptime: now,
        };
        Agent::start(config, self.clone(), self.clone(), boot, now).unwrap()
    }

    fn run(&self, agent: &mut TestAgent, millis: u64) {
        let end = self.with(|cabinet| cabinet.now + millis);
        while self.with(|cabinet| cabinet.now) < end {
            agent.on_tick(self.with(|cabinet| cabinet.now()));
            for _ in 0..5 {
                self.with(Cabinet::step);
            }
        }
    }

    fn shows(&self, sign: &str) -> Option<OutputValue> {
        self.with(|cabinet| cabinet.signs[sign].clone())
    }

    fn changes(&self, sign: &str) -> usize {
        let sign = DeviceId::new(sign);
        self.with(|cabinet| cabinet.changes.iter().filter(|id| **id == sign).count())
    }
}

/// A command of an operator, or for the plan `p`. Without a speed it is a release.
fn command(sign: &str, sequence: u64, plan: bool, speed: Option<u32>) -> Command {
    let (source, action) = match (plan, speed) {
        (true, None) => (SourceClass::ResponsePlan, CommandAction::Release),
        (true, Some(_)) => (SourceClass::ResponsePlan, CommandAction::Set),
        (false, None) => (SourceClass::Operator, CommandAction::Release),
        (false, Some(_)) => (SourceClass::Operator, CommandAction::Set),
    };
    Command {
        device_id: sign.into(),
        epoch: Some(1),
        sequence: Some(sequence),
        expires_at_ms: Some(1_000_000),
        source_class: Some(source.into()),
        value: speed.map(kmh),
        action: action.into(),
        plan: plan.then(|| PlanClaim {
            plan_id: "p".into(),
            ..PlanClaim::default()
        }),
    }
}

fn send(agent: &mut TestAgent, command: &Command) -> AckResult {
    agent.on_command(WALL, command).result()
}

/// The power of a cabinet fails, an hour after a command. The controller of the sign needs
/// longer to start than the agent does, and refuses everything until then.
#[test]
fn inv_12_15_a_controller_that_starts_last_loses_no_command() {
    for driver_is_late in [false, true] {
        let bench = Bench::new(&["s1"]);
        let mut agent = bench.start(1);
        let plan = command("s1", 1, true, Some(60));
        assert_eq!(send(&mut agent, &plan), AckResult::Applied);
        bench.run(&mut agent, 3_600_000);
        drop(agent);
        bench.with(|cabinet| {
            cabinet.signs.insert("s1".into(), None);
            cabinet.refuses.insert(("s1".into(), None));
            cabinet.running = !driver_is_late;
        });
        let mut agent = bench.start(2);
        bench.with(|cabinet| cabinet.running = true);
        bench.run(&mut agent, 20_000);
        bench.with(|cabinet| cabinet.refuses.clear());
        bench.run(&mut agent, 40_000);
        assert_eq!(bench.shows("s1"), Some(kmh(60)));
        assert_eq!(send(&mut agent, &plan), AckResult::AlreadyApplied);
        assert_eq!(bench.changes("s1"), 2);
    }
}

/// One of two signs answers too late or not at all when both are released. It goes to its new
/// value once, and the other does not wait for it.
#[test]
fn inv_10_a_sign_that_answers_late_is_not_brought_back() {
    for (takes, dead) in [(240, false), (350, false), (700, false), (350, true)] {
        let bench = Bench::new(&["s1", "s2"]);
        let mut agent = bench.start(1);
        for sign in ["s1", "s2"] {
            let set = command(sign, 1, true, Some(60));
            assert_eq!(send(&mut agent, &set), AckResult::Applied);
        }
        bench.run(&mut agent, 2_000);
        bench.with(|cabinet| {
            cabinet.takes.insert("s1".into(), takes);
            cabinet.refuses.extend(dead.then(|| ("s1".into(), None)));
            cabinet.changes.clear();
        });
        for sign in ["s1", "s2"] {
            send(&mut agent, &command(sign, 2, true, None));
        }
        bench.run(&mut agent, 10_000);
        assert_eq!(bench.shows("s2"), Some(kmh(DEFAULT)), "{takes}");
        assert_eq!(bench.changes("s2"), 1, "{takes}");
        bench.run(&mut agent, 110_000);
        assert_eq!(bench.changes("s1"), usize::from(!dead), "{takes}");
        assert_eq!(agent.output("s2"), Some(&kmh(DEFAULT)));
    }
}

/// Leaves an agent that has started without its driver and does not know yet what became of
/// the last command, which was sent after a plan with 100 and an override with 80. The power
/// failed before the sign came to show it.
fn unsettled(last: &Command) -> (Bench, TestAgent) {
    let bench = Bench::new(&["s1"]);
    let mut agent = bench.start(1);
    for before in [
        command("s1", 1, true, Some(100)),
        command("s1", 2, false, Some(80)),
    ] {
        assert_eq!(send(&mut agent, &before), AckResult::Applied);
    }
    assert_eq!(send(&mut agent, last), AckResult::Applied);
    drop(agent);
    bench.with(|cabinet| {
        cabinet.running = false;
        cabinet.signs.insert("s1".into(), Some(kmh(80)));
    });
    let mut agent = bench.start(2);
    assert_eq!(send(&mut agent, last), AckResult::StorageFailed);
    (bench, agent)
}

fn operator(agent: &TestAgent) -> Option<OutputValue> {
    agent.slots("s1").unwrap().operator.clone()
}

/// What the cabinet's own slot asks for is refused. That says nothing about the command.
#[test]
fn inv_12_a_refused_maintenance_value_settles_nothing() {
    let last = command("s1", 3, false, Some(60));
    let (bench, mut agent) = unsettled(&last);
    bench.with(|cabinet| {
        cabinet.running = true;
        cabinet.refuses.insert(("s1".into(), Some(50)));
    });
    assert!(agent.set_maintenance(&"s1".into(), Some(kmh(50))).is_err());
    bench.run(&mut agent, 3_000);
    assert_eq!(operator(&agent), Some(kmh(60)));
    let _ = agent.set_maintenance(&"s1".into(), None);
    bench.run(&mut agent, 3_000);
    assert_eq!(send(&mut agent, &last), AckResult::AlreadyApplied);
    assert_eq!(bench.shows("s1"), Some(kmh(60)));
}

/// A release while a command is unsettled stands, and leaves the way back from that command.
#[test]
fn inv_12_a_release_leaves_an_unsettled_command_as_it_was() {
    let last = command("s1", 3, false, Some(60));
    let (bench, mut agent) = unsettled(&last);
    let release = command("s1", 4, true, None);
    for _ in 0..2 {
        // Its own outcome is known.
        assert_eq!(send(&mut agent, &release), AckResult::ControllerRejected);
    }
    bench.with(|cabinet| {
        cabinet.running = true;
        cabinet.refuses.insert(("s1".into(), Some(60)));
    });
    bench.run(&mut agent, 10_000);
    assert_eq!(operator(&agent), Some(kmh(80)));
    assert!(agent.slots("s1").unwrap().plans.is_empty());
    assert_eq!(bench.shows("s1"), Some(kmh(80)));
}

/// Nor does another command take that way back that is refused itself.
#[test]
fn inv_12_a_refused_command_leaves_an_unsettled_one_as_it_was() {
    let last = command("s1", 3, false, Some(60));
    let (bench, mut agent) = unsettled(&last);
    let next = command("s1", 4, false, Some(50));
    assert_eq!(send(&mut agent, &next), AckResult::ControllerRejected);
    bench.with(|cabinet| {
        cabinet.running = true;
        cabinet.refuses.insert(("s1".into(), Some(60)));
    });
    bench.run(&mut agent, 10_000);
    assert_eq!(operator(&agent), Some(kmh(80)));
    assert_eq!(bench.shows("s1"), Some(kmh(80)));
    assert_eq!(send(&mut agent, &next), AckResult::ControllerRejected);
}

/// While the disk is full, nobody hears that a command was refused which a restart may yet
/// carry out.
#[test]
fn inv_12_a_refusal_that_cannot_be_saved_stays_in_doubt() {
    let last = command("s1", 3, false, Some(60));
    let (bench, mut agent) = unsettled(&last);
    bench.with(|cabinet| {
        (cabinet.running, cabinet.disk_full) = (true, true);
        cabinet.refuses.insert(("s1".into(), Some(60)));
    });
    bench.run(&mut agent, 5_000);
    assert_eq!(bench.shows("s1"), Some(kmh(80)));
    assert!(agent.unsaved() && agent.in_doubt(&last));
    assert_eq!(send(&mut agent, &last), AckResult::StorageFailed);
    bench.with(|cabinet| cabinet.disk_full = false);
    bench.run(&mut agent, 2_000);
    assert_eq!(send(&mut agent, &last), AckResult::ControllerRejected);
}

/// AC10: a sign that has failed is not said to show what it showed before.
#[test]
fn inv_12_a_failed_sign_acknowledges_nothing() {
    let bench = Bench::new(&["s1"]);
    let mut agent = bench.start(1);
    let set = |sequence, plan| command("s1", sequence, plan, Some(60));
    assert_eq!(send(&mut agent, &set(1, false)), AckResult::Applied);
    bench.with(|cabinet| {
        cabinet.signs.insert("s1".into(), None);
        cabinet.refuses.insert(("s1".into(), None));
    });
    bench.run(&mut agent, 5_000);
    assert_eq!(
        send(&mut agent, &set(2, true)),
        AckResult::ControllerRejected
    );
    bench.with(|cabinet| cabinet.running = false);
    bench.run(&mut agent, 5_000);
    assert_eq!(
        send(&mut agent, &set(3, true)),
        AckResult::ControllerRejected
    );
    // A driver that has missed one answer is asked again once it says something.
    bench.with(|cabinet| {
        cabinet.running = true;
        cabinet.refuses.clear();
        cabinet.takes.insert("s1".into(), 400);
    });
    bench.run(&mut agent, 40_000);
    assert_eq!(bench.shows("s1"), Some(kmh(60)));
    let late = command("s1", 4, false, Some(80));
    assert_eq!(send(&mut agent, &late), AckResult::ControllerRejected);
    bench.with(|cabinet| cabinet.takes.clear());
    bench.run(&mut agent, 3_000);
    let again = command("s1", 5, false, Some(80));
    assert_eq!(send(&mut agent, &again), AckResult::Applied);
}

#[derive(Clone, Debug)]
enum Event {
    /// Sign, whether for a plan, and the speed or a release.
    Send(usize, bool, Option<u32>),
    /// The last command to a sign comes again, by way of the other site.
    Repeat(usize),
    Maintenance(usize, Option<u32>),
    Run(u64),
    RestartAgent,
    Running(bool),
    Takes(usize, u64),
    Refuses(usize, Option<u32>),
    Recovers,
    GoesDark(usize),
    DiskFull(bool),
}

const SIGNS: [&str; 2] = ["s1", "s2"];

fn event() -> impl Strategy<Value = Event> {
    let speed = || prop::sample::select(vec![50, 60, 80]);
    let speed_or_none = || prop::option::weighted(0.7, speed());
    prop_oneof![
        8 => (0..2usize, any::<bool>(), speed_or_none()).prop_map(|(s, p, v)| Event::Send(s, p, v)),
        3 => (0..2usize).prop_map(Event::Repeat),
        1 => (0..2usize, speed_or_none()).prop_map(|(s, v)| Event::Maintenance(s, v)),
        8 => (0..3_000u64).prop_map(Event::Run),
        3 => Just(Event::RestartAgent),
        2 => any::<bool>().prop_map(Event::Running),
        2 => (0..2usize, prop::sample::select(vec![20, 240, 350, 700]))
            .prop_map(|(s, takes)| Event::Takes(s, takes)),
        2 => (0..2usize, speed_or_none()).prop_map(|(s, v)| Event::Refuses(s, v)),
        2 => Just(Event::Recovers),
        1 => (0..2usize).prop_map(Event::GoesDark),
        1 => any::<bool>().prop_map(Event::DiskFull),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_500))]

    /// AC1, AC9, AC10: whatever happens, a command that was refused never holds a slot
    /// afterwards, one that was applied is said to be so ever after, and in the end every sign
    /// shows what its slots call for.
    #[test]
    fn inv_10_12_15_signs_slots_and_answers_agree(
        events in prop::collection::vec(event(), 0..60),
    ) {
        let bench = Bench::new(&SIGNS);
        let mut boot = 1;
        let mut agent = bench.start(boot);
        let mut sequence = 0;
        let mut last: [Option<(Command, AckResult)>; 2] = [None, None];
        for event in events {
            match event {
                Event::Send(sign, plan, speed) => {
                    sequence += 1;
                    let command = command(SIGNS[sign], sequence, plan, speed);
                    let result = send(&mut agent, &command);
                    last[sign] = (result != AckResult::StorageFailed).then_some((command, result));
                }
                Event::Repeat(sign) => {
                    if let Some((command, first)) = &last[sign] {
                        let again = send(&mut agent, command);
                        let release = command.value.is_none();
                        let agrees = match first {
                            AckResult::Applied => matches!(
                                again,
                                AckResult::AlreadyApplied | AckResult::StorageFailed
                            ),
                            _ => again == *first || again == AckResult::StorageFailed,
                        };
                        // The power may have failed before the outcome was on disk, and the
                        // controller may have changed its mind.
                        prop_assert!(agrees || release || boot > 1, "{first:?}, then {again:?}");
                    }
                }
                Event::Maintenance(sign, speed) => {
                    let _ = agent.set_maintenance(&SIGNS[sign].into(), speed.map(kmh));
                }
                Event::Run(millis) => bench.run(&mut agent, millis),
                Event::RestartAgent => {
                    drop(agent);
                    boot += 1;
                    agent = bench.start(boot);
                }
                Event::Running(running) => bench.with(|cabinet| cabinet.running = running),
                Event::Takes(sign, takes) => {
                    bench.with(|cabinet| cabinet.takes.insert(SIGNS[sign].into(), takes));
                }
                Event::Refuses(sign, speed) => {
                    bench.with(|cabinet| cabinet.refuses.insert((SIGNS[sign].into(), speed)));
                }
                Event::Recovers => bench.with(|cabinet| cabinet.refuses.clear()),
                Event::GoesDark(sign) => {
                    bench.with(|cabinet| cabinet.signs.insert(SIGNS[sign].into(), None));
                }
                Event::DiskFull(full) => bench.with(|cabinet| cabinet.disk_full = full),
            }
        }
        bench.with(|cabinet| {
            (cabinet.running, cabinet.disk_full) = (true, false);
            cabinet.refuses.clear();
            cabinet.takes.clear();
        });
        bench.run(&mut agent, 40_000);
        for (sign, last) in SIGNS.iter().zip(last) {
            let wanted = agent.slots(sign).unwrap().resolve().unwrap_or(kmh(DEFAULT));
            prop_assert_eq!(bench.shows(sign), Some(wanted.clone()));
            prop_assert_eq!(agent.output(sign), Some(&wanted));
            prop_assert!(bench.healthy(&(*sign).into()));
            if let Some((command, _)) = last {
                prop_assert_ne!(send(&mut agent, &command), AckResult::StorageFailed);
            }
        }
        // A restart changes nothing.
        let changes = bench.with(|cabinet| cabinet.changes.len());
        drop(agent);
        let mut agent = bench.start(boot + 1);
        bench.run(&mut agent, 5_000);
        prop_assert_eq!(bench.with(|cabinet| cabinet.changes.len()), changes);
    }
}
