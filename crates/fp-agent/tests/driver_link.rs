//! Spec 007: the link between the agent and a driver process.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use caudalis_fp_agent::{Answered, ControllerRejection, DriverLink, DriverStep};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::plugin::{DriverStatus, Show, Shown, SignStatus};
use caudalis_proto::{DeviceId, Uptime};
use proptest::prelude::*;

const SIGNS: [&str; 3] = ["s1", "s2", "s3"];

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

enum Said {
    Shown(Shown),
    Status(DriverStatus),
}

/// A driver process, its signs, and the bus in both directions. Requests and what the driver
/// says are carried apart, so that anything can happen between them.
struct Rig {
    now: Uptime,
    link: DriverLink,
    signs: BTreeMap<DeviceId, Option<OutputValue>>,
    to_driver: VecDeque<(DeviceId, Show)>,
    to_agent: VecDeque<Said>,
    /// The last request the driver process carried out, and whether it runs.
    done: (u64, u64),
    running: bool,
    /// The driver is stuck, and requests wait.
    stuck: bool,
    /// What each sign should show, what the agent knows that it does, and the request it waits for.
    wanted: BTreeMap<DeviceId, OutputValue>,
    believed: BTreeMap<DeviceId, OutputValue>,
    asked: Option<(DeviceId, OutputValue, Uptime, Option<Shown>)>,
    /// How often the agent had to wait for nothing.
    waits: u32,
    /// How many requests the driver has had.
    requests: u32,
}

impl Rig {
    fn new() -> Self {
        let ids = SIGNS.map(DeviceId::new);
        Self {
            now: Uptime::from_millis(10_000),
            link: DriverLink::new(9, ids.clone()),
            signs: ids.map(|id| (id, None)).into(),
            to_driver: VecDeque::new(),
            to_agent: VecDeque::new(),
            done: (0, 0),
            running: true,
            stuck: false,
            wanted: BTreeMap::new(),
            believed: BTreeMap::new(),
            asked: None,
            waits: 0,
            requests: 0,
        }
    }

    /// The driver carries out one request.
    fn work(&mut self) {
        if !self.running {
            self.to_driver.clear();
        }
        if self.stuck {
            return;
        }
        let Some((device, show)) = self.to_driver.pop_front() else {
            return;
        };
        self.requests += 1;
        self.done = (show.agent, show.request);
        // 55 has no face.
        let refused = show.value == Some(speed(55));
        if !refused {
            self.signs.insert(device, show.value);
        }
        self.to_agent.push_back(Said::Shown(Shown {
            request: show.request,
            agent: show.agent,
            refusal: if refused { "no face" } else { "" }.into(),
        }));
    }

    fn say_status(&mut self) {
        if self.stuck || !self.running {
            return;
        }
        let signs = self.signs.iter().map(|(device, shows)| SignStatus {
            device_id: device.as_str().into(),
            shows: shows.clone(),
            healthy: true,
        });
        self.to_agent.push_back(Said::Status(DriverStatus {
            agent: self.done.0,
            request: self.done.1,
            signs: signs.collect(),
        }));
    }

    /// The agent's listener takes one message from the driver.
    fn listen(&mut self) {
        let next = match self.to_agent.pop_front() {
            None => return,
            Some(Said::Status(status)) => self.link.on_status(self.now, &status),
            Some(Said::Shown(shown)) => match self.link.on_answer(self.now, &shown) {
                Answered::Asked => {
                    // The agent has not looked yet.
                    self.asked.as_mut().unwrap().3 = Some(shown);
                    None
                }
                Answered::Correction(next) => next,
                Answered::Nothing => None,
            },
        };
        self.to_driver.extend(next);
    }

    /// The agent asks. It goes on when it is told to [`Rig::finish`].
    fn ask(&mut self, sign: usize, kmh: u32) {
        self.finish();
        let (device, value) = (DeviceId::new(SIGNS[sign]), speed(kmh));
        if self.believed.get(&device) == Some(&value) {
            return self.want(device, value);
        }
        match self.link.show(self.now, &device, &value) {
            DriverStep::Shown => self.believe(device, value),
            DriverStep::Unreachable(_) => self.want(device, value),
            DriverStep::Ask(request, within) => {
                self.to_driver.push_back((device.clone(), request));
                self.asked = Some((device, value, self.now + within, None));
            }
        }
    }

    fn believe(&mut self, device: DeviceId, value: OutputValue) {
        self.wanted.insert(device.clone(), value.clone());
        self.believed.insert(device, value);
    }

    /// Like the agent, which tells the link what a sign should show although it could not be asked.
    fn want(&mut self, device: DeviceId, value: OutputValue) {
        self.link.expect(&device, &value);
        self.wanted.insert(device, value);
    }

    /// The agent looks for the answer, or gives up.
    fn finish(&mut self) {
        let Some((device, value, until, answer)) = self.asked.take() else {
            return;
        };
        if answer.is_none() {
            self.waits += 1;
            self.now = self.now.max(until);
        }
        match self.link.finish(&value, answer.as_ref()) {
            Ok(()) => self.believe(device, value),
            // The command is refused, so what was wanted before still is.
            Err(ControllerRejection::Refused(_)) => {}
            Err(_) => self.want(device, value),
        }
    }

    /// Everything arrives, and the agent waits for its answer.
    fn settle(&mut self) {
        while !(self.to_driver.is_empty() || self.stuck) || !self.to_agent.is_empty() {
            self.work();
            self.listen();
        }
        self.finish();
    }

    fn show(&mut self, sign: usize, kmh: u32) {
        self.ask(sign, kmh);
        self.settle();
    }

    fn status(&mut self) {
        self.say_status();
        self.settle();
    }

    fn pass(&mut self, millis: u64) {
        self.now = self.now + Duration::from_millis(millis);
    }

    /// The agent starts again. It has on its disk what it wants.
    fn restart_agent(&mut self, agent: u64) {
        self.asked = None;
        self.believed.clear();
        self.link = DriverLink::new(agent, SIGNS.map(DeviceId::new));
        for (device, value) in &self.wanted {
            self.link.expect(device, value);
        }
    }

    fn healthy(&self) -> [bool; 3] {
        SIGNS.map(|sign| self.link.healthy(self.now, &sign.into()))
    }
}

#[derive(Clone, Debug)]
enum Step {
    Ask(usize, u32),
    Finish,
    Work,
    SayStatus,
    Listen,
    LoseRequest,
    LoseAnswer,
    RestartDriver,
    StopDriver,
    RestartAgent,
    Stuck(bool),
    /// Somebody pulls the plug of a sign, or it shows something of its own.
    Changes(usize, Option<u32>),
    Pass(u64),
}

fn step() -> impl Strategy<Value = Step> {
    let kmh = prop::sample::select(vec![50, 55, 60, 80]);
    prop_oneof![
        5 => (0..3usize, kmh).prop_map(|(sign, kmh)| Step::Ask(sign, kmh)),
        5 => Just(Step::Finish),
        6 => Just(Step::Work),
        5 => Just(Step::SayStatus),
        9 => Just(Step::Listen),
        1 => Just(Step::LoseRequest),
        1 => Just(Step::LoseAnswer),
        1 => Just(Step::RestartDriver),
        1 => Just(Step::StopDriver),
        1 => Just(Step::RestartAgent),
        1 => any::<bool>().prop_map(Step::Stuck),
        1 => (0..3usize, prop::option::of(prop::sample::select(vec![50, 60, 80])))
            .prop_map(|(sign, kmh)| Step::Changes(sign, kmh)),
        3 => (0..700u64).prop_map(Step::Pass),
    ]
}

/// Without anything that changes a sign or the driver without the agent. Time passes only where the
/// agent waits.
fn honest_steps() -> impl Strategy<Value = Vec<Step>> {
    let kmh = prop::sample::select(vec![50, 60, 80]);
    let step = prop_oneof![
        5 => (0..3usize, kmh).prop_map(|(sign, kmh)| Step::Ask(sign, kmh)),
        5 => Just(Step::Finish),
        6 => Just(Step::Work),
        5 => Just(Step::SayStatus),
        9 => Just(Step::Listen),
        1 => Just(Step::LoseRequest),
        1 => Just(Step::LoseAnswer),
        1 => any::<bool>().prop_map(Step::Stuck),
    ];
    prop::collection::vec(step, 0..80)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    /// AC1.
    #[test]
    fn inv_10_every_sign_comes_to_show_what_the_agent_wants(
        starts_late in any::<bool>(),
        steps in prop::collection::vec(step(), 0..80),
    ) {
        let mut rig = Rig::new();
        for sign in SIGNS {
            rig.wanted.insert(sign.into(), speed(100));
        }
        rig.running = !starts_late;
        rig.restart_agent(9);
        let mut agents = 9;
        rig.status();
        for step in steps {
            match step {
                Step::Ask(sign, kmh) => rig.ask(sign, kmh),
                Step::Finish => rig.finish(),
                Step::Work => rig.work(),
                Step::SayStatus => rig.say_status(),
                Step::Listen => rig.listen(),
                Step::LoseRequest => drop(rig.to_driver.pop_front()),
                Step::LoseAnswer => drop(rig.to_agent.pop_front()),
                Step::RestartDriver => (rig.running, rig.done) = (true, (0, 0)),
                Step::StopDriver => rig.running = false,
                Step::RestartAgent => {
                    agents += 1;
                    rig.restart_agent(agents);
                }
                Step::Stuck(stuck) => rig.stuck = stuck,
                Step::Changes(sign, kmh) => {
                    rig.signs.insert(SIGNS[sign].into(), kmh.map(speed));
                }
                Step::Pass(millis) => rig.pass(millis),
            }
        }
        (rig.stuck, rig.running) = (false, true);
        rig.settle();
        // The longest pause after a correction that failed is 30 s.
        for _ in 0..70 {
            rig.pass(500);
            rig.status();
        }
        // It has no face for this one, which the agent could not know if it did not answer.
        let possible = |value: &OutputValue| *value != speed(55);
        for (device, value) in rig.wanted.iter().filter(|(_, value)| possible(value)) {
            prop_assert_eq!(rig.signs[device].as_ref(), Some(value));
            prop_assert!(rig.link.healthy(rig.now, device));
        }
        if !rig.wanted.values().all(possible) {
            return Ok(());
        }
        // And there it stays.
        let requests = rig.requests;
        rig.pass(500);
        rig.status();
        prop_assert_eq!(rig.requests, requests);
    }

    /// As long as no sign changes by itself, the agent is never told anything about one that is
    /// not so, whatever is lost or comes late.
    #[test]
    fn inv_10_nothing_is_said_of_a_sign_that_is_not_so(steps in honest_steps()) {
        let mut rig = Rig::new();
        for sign in SIGNS {
            rig.wanted.insert(sign.into(), speed(100));
        }
        rig.restart_agent(9);
        for step in steps {
            match step {
                Step::Ask(sign, kmh) => rig.ask(sign, kmh),
                Step::Finish => rig.finish(),
                Step::Work => rig.work(),
                Step::SayStatus => rig.say_status(),
                Step::Listen => rig.listen(),
                Step::LoseRequest => drop(rig.to_driver.pop_front()),
                Step::LoseAnswer => drop(rig.to_agent.pop_front()),
                Step::Stuck(stuck) => rig.stuck = stuck,
                other => unreachable!("{other:?}"),
            }
            if rig.asked.is_some() {
                // The agent knows that it does not know.
                continue;
            }
            for (device, value) in &rig.wanted {
                // The second is what a command would be told.
                let step = rig.link.clone().show(rig.now, device, value);
                if rig.link.healthy(rig.now, device) || step == DriverStep::Shown {
                    prop_assert_eq!(rig.signs[device].as_ref(), Some(value));
                }
            }
        }
    }
}

/// AC2.
#[test]
fn a_driver_that_hangs_costs_one_wait() {
    let mut rig = Rig::new();
    rig.status();
    rig.stuck = true;
    for _ in 0..10 {
        for sign in 0..3 {
            rig.show(sign, 60);
        }
        rig.pass(100);
    }
    assert_eq!(rig.waits, 1);
}

/// AC5, and AC4 as far as the agent can see to it.
#[test]
fn inv_15_a_restarted_driver_is_told_only_what_is_not_so() {
    let mut rig = Rig::new();
    rig.status();
    for sign in 0..3 {
        rig.show(sign, 60);
    }
    rig.running = false;
    rig.pass(2_000);
    assert_eq!(rig.healthy(), [false; 3]);
    // Meanwhile one sign lost its power.
    rig.signs.insert("s2".into(), None);
    (rig.running, rig.done, rig.requests) = (true, (0, 0), 0);
    rig.say_status();
    rig.listen();
    assert_eq!(rig.healthy(), [true, false, true]);
    assert_eq!(rig.to_driver[0].0, "s2".into());
    rig.settle();
    assert_eq!((rig.requests, rig.healthy()), (1, [true; 3]));
    // Nor is it asked for what it shows already.
    rig.show(0, 60);
    assert_eq!((rig.requests, rig.waits), (1, 0));
}

/// AC9: the agent starts before the driver.
#[test]
fn inv_15_a_driver_that_comes_late_is_told_what_was_saved() {
    let mut rig = Rig::new();
    rig.wanted = SIGNS.map(|sign| (sign.into(), speed(60))).into();
    rig.signs.insert("s1".into(), Some(speed(60)));
    rig.running = false;
    rig.restart_agent(10);
    let step = rig.link.show(rig.now, &"s1".into(), &speed(60));
    assert!(matches!(step, DriverStep::Unreachable(_)));
    rig.pass(4_000);
    rig.running = true;
    assert_eq!(rig.healthy(), [false; 3]);
    rig.status();
    // The one that shows it already is left alone.
    assert_eq!((rig.requests, rig.healthy()), (2, [true; 3]));
}

/// AC10: the driver's status comes right behind its answer, and is read first.
#[test]
fn inv_10_a_status_behind_an_answer_undoes_nothing() {
    let mut rig = Rig::new();
    rig.status();
    rig.show(0, 60);
    rig.ask(0, 80);
    rig.work();
    rig.say_status();
    rig.listen();
    rig.listen();
    assert!(rig.to_driver.is_empty());
    rig.finish();
    rig.status();
    assert_eq!(rig.signs["s1"], Some(speed(80)));
    // Two for the commands, and none to correct anything.
    assert_eq!(rig.requests, 2);
}

/// AC10: a sign shows by itself what an operator then asks for, but it is being corrected.
#[test]
fn inv_10_a_correction_under_way_does_not_undo_a_command() {
    let mut rig = Rig::new();
    rig.status();
    rig.show(0, 60);
    rig.signs.insert("s1".into(), Some(speed(80)));
    rig.pass(500);
    rig.say_status();
    rig.listen();
    assert_eq!(rig.to_driver.len(), 1);
    // It has to wait behind the correction, and may take as long for that.
    let asked = rig.now;
    rig.ask(0, 80);
    assert_eq!(
        rig.asked.as_ref().unwrap().2,
        asked + Duration::from_millis(600)
    );
    rig.settle();
    assert_eq!(rig.believed["s1"], speed(80));
    assert_eq!(rig.signs["s1"], Some(speed(80)));
}

/// An answer says what the sign was asked for, and not what it should show by now.
#[test]
fn inv_10_a_late_answer_to_a_correction_does_not_count_for_the_next_command() {
    let mut rig = Rig::new();
    rig.status();
    rig.show(0, 60);
    rig.signs.insert("s1".into(), Some(speed(80)));
    rig.pass(500);
    // The driver sees it, and is to put it right. Then it hangs.
    rig.say_status();
    rig.listen();
    rig.stuck = true;
    rig.ask(0, 50);
    rig.finish();
    // The agent has given up on the answer, and wants the sign to show it all the same.
    rig.link.expect(&"s1".into(), &speed(50));
    rig.stuck = false;
    rig.work();
    rig.listen();
    assert_eq!(rig.signs["s1"], Some(speed(60)));
    assert_eq!(rig.healthy(), [false; 3]);
    rig.settle();
    rig.status();
    assert_eq!(rig.signs["s1"], Some(speed(50)));
    assert!(rig.healthy()[0]);
}

/// AC11: a sign that cannot be corrected does not keep the driver busy.
#[test]
fn a_sign_that_cannot_be_corrected_is_left_alone_for_a_while() {
    let mut rig = Rig::new();
    // Its disk says 55, which this driver refuses.
    rig.wanted.insert("s1".into(), speed(55));
    rig.restart_agent(10);
    for _ in 0..240 {
        rig.pass(500);
        rig.status();
    }
    // After 0, 1, 3, 7, 15, 31, 61, 91 and 121 s.
    assert!((7..=9).contains(&rig.requests), "{}", rig.requests);
    assert_eq!(rig.healthy(), [false; 3]);
}

#[test]
fn only_its_own_answers_count() {
    let mut rig = Rig::new();
    rig.status();
    rig.ask(0, 60);
    let request = rig.to_driver[0].1.request;
    let answer = |agent, request| Shown {
        request,
        agent,
        refusal: String::new(),
    };
    // Of an earlier agent, of another request, and the right one.
    for (agent, request, expected) in [
        (8, request, Answered::Nothing),
        (9, request + 1, Answered::Nothing),
        (9, request, Answered::Asked),
    ] {
        let answered = rig.link.on_answer(rig.now, &answer(agent, request));
        assert_eq!(answered, expected);
    }
    let refused = Shown {
        refusal: "no face".into(),
        ..answer(9, request)
    };
    let result = rig.link.finish(&speed(60), Some(&refused));
    assert_eq!(result, Err(ControllerRejection::Refused("no face".into())));
    let unheard = rig.link.show(rig.now, &"s9".into(), &speed(60));
    assert!(matches!(unheard, DriverStep::Unreachable(_)));
}

/// What the driver says about a sign's health is believed.
#[test]
fn a_faulty_sign_is_not_healthy() {
    let mut rig = Rig::new();
    rig.status();
    rig.show(0, 60);
    let status = |healthy| DriverStatus {
        agent: 9,
        request: 1,
        signs: vec![SignStatus {
            device_id: "s1".into(),
            shows: Some(speed(60)),
            healthy,
        }],
    };
    rig.link.on_status(rig.now, &status(false));
    assert!(!rig.healthy()[0]);
    rig.link.on_status(rig.now, &status(true));
    assert!(rig.healthy()[0]);
}

/// Spec 007, A15: a sign that has failed is asked, though it is said to show the value already, so
/// that nothing is acknowledged for it that the driver does not answer for.
#[test]
fn inv_12_a_sign_that_is_not_healthy_is_asked_for_what_it_shows() {
    let mut rig = Rig::new();
    rig.status();
    rig.show(0, 60);
    let status = |healthy| DriverStatus {
        agent: 9,
        request: 1,
        signs: vec![SignStatus {
            device_id: "s1".into(),
            shows: Some(speed(60)),
            healthy,
        }],
    };
    rig.link.on_status(rig.now, &status(true));
    let step = rig.link.show(rig.now, &"s1".into(), &speed(60));
    assert!(matches!(step, DriverStep::Shown));
    rig.link.on_status(rig.now, &status(false));
    let step = rig.link.show(rig.now, &"s1".into(), &speed(60));
    assert!(matches!(step, DriverStep::Ask(..)));
}
