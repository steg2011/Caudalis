//! Spec 007: the link between the agent and a driver process.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, VecDeque};

use caudalis_fp_agent::{DriverLink, DriverStep};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::plugin::{DriverStatus, Show, Shown, SignStatus};
use caudalis_proto::{DeviceId, Uptime};
use proptest::prelude::*;

const SIGNS: [&str; 3] = ["s1", "s2", "s3"];

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

/// A driver process, its signs, and the bus in both directions.
struct Rig {
    now: Uptime,
    link: DriverLink,
    signs: BTreeMap<DeviceId, Option<OutputValue>>,
    requests: VecDeque<(DeviceId, Show)>,
    /// The last request the driver process carried out, and whether it runs.
    done: (u64, u64),
    running: bool,
    /// The driver is stuck, and requests wait.
    stuck: bool,
    /// What the agent was told.
    believed: BTreeMap<DeviceId, OutputValue>,
    /// How often the agent had to wait for nothing.
    waits: u32,
}

impl Rig {
    fn new() -> Self {
        let ids = SIGNS.map(DeviceId::new);
        Self {
            now: Uptime::from_millis(10_000),
            link: DriverLink::new(9, ids.clone()),
            signs: ids.map(|id| (id, None)).into(),
            requests: VecDeque::new(),
            done: (0, 0),
            running: true,
            stuck: false,
            believed: BTreeMap::new(),
            waits: 0,
        }
    }

    /// The driver carries out what has come. Returns its answers.
    fn work(&mut self) -> Vec<Shown> {
        if self.stuck || !self.running {
            if !self.running {
                self.requests.clear();
            }
            return Vec::new();
        }
        let requests = std::mem::take(&mut self.requests);
        let shown = requests.into_iter().map(|(device, show)| {
            self.done = (show.agent, show.request);
            // 55 has no face.
            let refused = show.value == Some(speed(55));
            if !refused {
                self.signs.insert(device, show.value);
            }
            Shown {
                request: show.request,
                agent: show.agent,
                refusal: if refused { "no face" } else { "" }.into(),
            }
        });
        shown.collect()
    }

    fn show(&mut self, sign: usize, kmh: u32, request_lost: bool, answer_lost: bool) {
        let (device, value) = (DeviceId::new(SIGNS[sign]), speed(kmh));
        let result = match self.link.show(self.now, &device, &value) {
            DriverStep::Shown => Ok(()),
            DriverStep::Refuse(reason) => Err(reason.to_owned()),
            DriverStep::Ask(request) => {
                if !request_lost {
                    self.requests.push_back((device.clone(), request.clone()));
                }
                let mut answers = self.work().into_iter();
                let answer = answers.find(|a| DriverLink::matches(&request, a) && !answer_lost);
                self.waits += u32::from(answer.is_none());
                self.link.answered(&device, &value, answer.as_ref())
            }
        };
        if result.is_ok() {
            self.believed.insert(device, value);
        }
    }

    fn status(&mut self, lost: bool) {
        self.work();
        if self.stuck || !self.running || lost {
            return;
        }
        let signs = self.signs.iter().map(|(device, shows)| SignStatus {
            device_id: device.as_str().into(),
            shows: shows.clone(),
            healthy: true,
        });
        let status = DriverStatus {
            agent: self.done.0,
            request: self.done.1,
            signs: signs.collect(),
        };
        self.requests.extend(self.link.on_status(self.now, &status));
    }

    fn pass(&mut self, millis: u64) {
        self.now = Uptime::from_millis(self.now.as_millis() + millis);
    }
}

#[derive(Clone, Debug)]
enum Step {
    Show(usize, u32, bool, bool),
    Status(bool),
    LoseCorrections,
    Restart,
    Stop,
    Stuck(bool),
    /// Somebody pulls the plug of a sign, or it shows something of its own.
    Changes(usize, Option<u32>),
    Pass(u64),
}

fn step() -> impl Strategy<Value = Step> {
    let kmh = prop::sample::select(vec![50, 55, 60, 80]);
    prop_oneof![
        5 => (0..3usize, kmh, prop::bool::weighted(0.2), prop::bool::weighted(0.2))
            .prop_map(|(sign, kmh, a, b)| Step::Show(sign, kmh, a, b)),
        4 => prop::bool::weighted(0.2).prop_map(Step::Status),
        1 => Just(Step::LoseCorrections),
        1 => Just(Step::Restart),
        1 => Just(Step::Stop),
        1 => any::<bool>().prop_map(Step::Stuck),
        1 => (0..3usize, prop::option::of(prop::sample::select(vec![50, 60, 80])))
            .prop_map(|(sign, kmh)| Step::Changes(sign, kmh)),
        3 => (0..1_200u64).prop_map(Step::Pass),
    ]
}

proptest! {
    /// AC1.
    #[test]
    fn inv_10_every_sign_comes_to_show_what_the_agent_believes(
        steps in prop::collection::vec(step(), 0..60),
    ) {
        let mut rig = Rig::new();
        rig.status(false);
        for step in steps {
            match step {
                Step::Show(sign, kmh, a, b) => rig.show(sign, kmh, a, b),
                Step::Status(lost) => rig.status(lost),
                Step::LoseCorrections => rig.requests.clear(),
                Step::Restart => (rig.running, rig.done) = (true, (0, 0)),
                Step::Stop => rig.running = false,
                Step::Stuck(stuck) => rig.stuck = stuck,
                Step::Changes(sign, kmh) => {
                    rig.signs.insert(SIGNS[sign].into(), kmh.map(speed));
                }
                Step::Pass(millis) => rig.pass(millis),
            }
        }
        (rig.stuck, rig.running) = (false, true);
        for _ in 0..5 {
            rig.pass(500);
            rig.status(false);
        }
        for (device, value) in &rig.believed {
            prop_assert_eq!(rig.signs[device].as_ref(), Some(value));
            prop_assert!(rig.link.healthy(rig.now, device));
        }
    }
}

/// AC2.
#[test]
fn a_driver_that_hangs_costs_one_wait() {
    let mut rig = Rig::new();
    rig.status(false);
    rig.stuck = true;
    for _ in 0..10 {
        for sign in 0..3 {
            rig.show(sign, 60, false, false);
        }
        rig.pass(100);
    }
    assert_eq!(rig.waits, 1);
}

/// AC5, and AC4 as far as the agent can see to it.
#[test]
fn inv_15_a_restarted_driver_is_told_only_what_is_not_so() {
    let mut rig = Rig::new();
    rig.status(false);
    for sign in 0..3 {
        rig.show(sign, 60, false, false);
    }
    rig.running = false;
    rig.pass(2_000);
    let healthy = |rig: &Rig| SIGNS.map(|sign| rig.link.healthy(rig.now, &sign.into()));
    assert_eq!(healthy(&rig), [false; 3]);
    // Meanwhile one sign lost its power.
    rig.signs.insert("s2".into(), None);
    (rig.running, rig.done) = (true, (0, 0));
    rig.status(false);
    let asked: Vec<_> = rig
        .requests
        .iter()
        .map(|(device, _)| device.as_str())
        .collect();
    assert_eq!(asked, ["s2"]);
    assert_eq!(healthy(&rig), [true, false, true]);
    rig.pass(500);
    rig.status(false);
    rig.pass(500);
    rig.status(false);
    assert_eq!(healthy(&rig), [true; 3]);
    // Nor is it asked for what it shows already.
    rig.show(0, 60, true, true);
    assert_eq!(rig.waits, 0);
}
