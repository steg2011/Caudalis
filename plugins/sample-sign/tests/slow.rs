//! Spec 007: drivers that keep to the contract and are slow, late or have signs that fail, on a
//! real bus.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_fp_agent::host::{self, FieldConfig, FieldEvent};
use caudalis_fp_agent::{
    Agent, AgentConfig, Detectors, DeviceConfig, DeviceKind, DriversConfig, Reading, RemoteSigns,
    StateFile, StateStore,
};
use caudalis_host::{Clock, Incoming, Link, LinkConfig, SystemClock, random, subject};
use caudalis_integration::{Docker, NATS_IMAGE};
use caudalis_plugin_sdk::{Driver, DriverConfig, Refused, Sign, run_driver};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, AgentState, Command, CommandAck, DeviceState, Hello, OutputValue, Slots,
    SourceClass, Welcome,
};
use caudalis_proto::{DeviceId, Message, Uptime};

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

/// Signs that take their time. None can show 55.
#[derive(Clone)]
struct Slow {
    signs: Arc<Mutex<BTreeMap<DeviceId, Option<OutputValue>>>>,
    /// Every change of a sign.
    changes: Arc<Mutex<Vec<DeviceId>>>,
    takes: Duration,
    dead: Vec<&'static str>,
}

impl Slow {
    fn new(takes_ms: u64, ids: &[&str], shows: Option<u32>) -> Self {
        let signs = ids.iter().map(|id| ((*id).into(), shows.map(speed)));
        Self {
            signs: Arc::new(Mutex::new(signs.collect())),
            changes: Arc::default(),
            takes: Duration::from_millis(takes_ms),
            dead: Vec::new(),
        }
    }

    fn shows(&self, id: &str) -> Option<OutputValue> {
        self.signs.lock().unwrap()[id].clone()
    }

    fn set(&self, id: &str, kmh: Option<u32>) {
        let mut signs = self.signs.lock().unwrap();
        signs.insert(id.into(), kmh.map(speed));
    }
}

impl Driver for Slow {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), Refused> {
        if self.signs.lock().unwrap()[device].as_ref() == Some(value) {
            return Ok(());
        }
        std::thread::sleep(self.takes);
        if *value == speed(55) || self.dead.contains(&device.as_str()) {
            return Err(Refused("no face".into()));
        }
        self.changes.lock().unwrap().push(device.clone());
        let mut signs = self.signs.lock().unwrap();
        signs.insert(device.clone(), Some(value.clone()));
        Ok(())
    }

    fn signs(&mut self) -> Vec<Sign> {
        let signs = self.signs.lock().unwrap();
        let signs = signs.iter().map(|(device, shows)| Sign {
            device: device.clone(),
            shows: shows.clone(),
            healthy: !self.dead.contains(&device.as_str()),
        });
        signs.collect()
    }
}

struct Rig {
    _docker: Docker,
    server: String,
    clock: Arc<SystemClock>,
    dir: PathBuf,
}

type TestAgent = Agent<RemoteSigns, StateFile>;

impl Rig {
    fn new() -> Self {
        let docker = Docker::new();
        docker.run("nats", NATS_IMAGE, &["--addr", "0.0.0.0"]);
        let dir = std::env::temp_dir().join(format!("caudalis-slow-{:x}", random()));
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            server: format!("{}:4222", docker.address("nats")),
            _docker: docker,
            clock: Arc::new(SystemClock::new().unwrap()),
            dir,
        }
    }

    fn now(&self) -> Uptime {
        self.clock.now().uptime
    }

    fn start_driver(&self, name: &str, driver: &Slow) {
        let config = DriverConfig {
            name: name.into(),
            server: self.server.clone(),
            tls: None,
        };
        let (clock, driver) = (self.clock.clone(), driver.clone());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(run_driver(config, clock, driver));
        });
    }

    fn config(&self, drivers: &[(&str, &[&str])]) -> (AgentConfig, DriversConfig) {
        let device = DeviceConfig {
            kind: DeviceKind::Speed,
            default: speed(120),
            fallback: None,
        };
        let ids = drivers.iter().flat_map(|(_, ids)| ids.iter());
        let agent = AgentConfig {
            id: "fp1".into(),
            devices: ids.map(|id| ((*id).into(), device.clone())).collect(),
            expiry_tolerance: Duration::ZERO,
            algorithm_timeout: Duration::from_secs(60),
            claim_hold: Duration::from_secs(60),
            snapshot_every: Duration::from_secs(5),
            shared: Default::default(),
            most: caudalis_fp_agent::MOST_DEVICES,
        };
        let drivers = drivers.iter().map(|(name, ids)| {
            let ids = ids.iter().map(|id| (*id).into()).collect();
            ((*name).to_owned(), ids)
        });
        let drivers = DriversConfig {
            server: self.server.clone(),
            tls: None,
            drivers: drivers.collect(),
            shared: Default::default(),
            stations: Default::default(),
        };
        (agent, drivers)
    }

    fn agent(&self, drivers: &[(&str, &[&str])]) -> TestAgent {
        let (config, drivers) = self.config(drivers);
        let signs = RemoteSigns::start(drivers, self.clock.clone()).unwrap();
        let mut state = StateFile(self.dir.join("state"));
        // It has run before, and a site has said that its signs may show their defaults.
        if state.load().unwrap().is_none() {
            let device = |id: &DeviceId| DeviceState {
                device_id: id.to_string(),
                slots: Some(Slots::default()),
                ..DeviceState::default()
            };
            let settled = AgentState {
                devices: config.devices.keys().map(device).collect(),
                ..AgentState::default()
            };
            state.save(settled.encode_to_vec().into()).unwrap();
        }
        Agent::start(config, signs, state, random(), self.clock.now()).unwrap()
    }

    fn command(&self, sign: &str, sequence: u64, kmh: u32) -> Command {
        let now = self.clock.now().wall;
        Command {
            epoch: Some(1),
            sequence: Some(sequence),
            expires_at_ms: Some((now + Duration::from_secs(10)).as_millis()),
            source_class: Some(SourceClass::Operator.into()),
            device_id: sign.into(),
            value: Some(speed(kmh)),
            ..Command::default()
        }
    }

    fn tell(&self, agent: &mut TestAgent, sign: &str, sequence: u64, kmh: u32) -> CommandAck {
        let command = self.command(sign, sequence, kmh);
        agent.on_command(self.clock.now().wall, &command)
    }

    fn run(&self, agent: &mut TestAgent, millis: u64) {
        let end = self.now() + Duration::from_millis(millis);
        while self.now() < end {
            agent.on_tick(self.now());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// AC9: two commands are acknowledged. Then the cabinet restarts, and the driver comes four
/// seconds after the agent. Meanwhile one sign lost its display.
#[test]
fn inv_10_15_a_driver_that_starts_late() {
    let rig = Rig::new();
    let ids = ["s1", "s2"];
    rig.start_driver("before", &Slow::new(0, &ids, None));
    let mut agent = rig.agent(&[("before", &ids)]);
    for (sign, kmh) in [("s1", 50), ("s2", 60)] {
        let ack = rig.tell(&mut agent, sign, 1, kmh);
        assert_eq!(ack.result(), AckResult::Applied, "{ack:?}");
    }
    drop(agent);
    let driver = Slow::new(0, &ids, None);
    driver.set("s2", Some(60));
    let mut agent = rig.agent(&[("after", &ids)]);
    rig.run(&mut agent, 1_000);
    agent.on_connect(rig.now(), "a".into(), true);
    let report = agent.take_report(rig.now()).unwrap();
    assert!(report.devices.iter().all(|device| device.faulty));
    rig.start_driver("after", &driver);
    rig.run(&mut agent, 3_000);
    assert_eq!(driver.shows("s1"), Some(speed(50)));
    assert_eq!(driver.shows("s2"), Some(speed(60)));
    assert_eq!(agent.output("s2"), Some(&speed(60)));
    // The one that was right has not been touched.
    assert_eq!(*driver.changes.lock().unwrap(), ["s1".into()]);
}

/// AC10: the late answer of one driver is not taken for that of another.
#[test]
fn inv_14_an_answer_of_another_driver_does_not_count() {
    let rig = Rig::new();
    let slow = Slow::new(380, &["x1"], Some(120));
    let refusing = Slow::new(200, &["y1"], Some(120));
    rig.start_driver("x", &slow);
    rig.start_driver("y", &refusing);
    let mut agent = rig.agent(&[("x", &["x1"]), ("y", &["y1"])]);
    let late = rig.tell(&mut agent, "x1", 1, 50);
    assert_eq!(late.result(), AckResult::ControllerRejected);
    let refused = rig.tell(&mut agent, "y1", 1, 55);
    assert_eq!(refused.result(), AckResult::ControllerRejected);
    assert!(refused.detail.contains("no face"), "{refused:?}");
    // The one that came too late is taken back.
    rig.run(&mut agent, 3_000);
    assert_eq!(slow.shows("x1"), Some(speed(120)));
}

/// AC10: each command changes the sign once.
#[test]
fn inv_10_the_agent_does_not_undo_its_own_command() {
    let rig = Rig::new();
    let driver = Slow::new(200, &["s1"], Some(120));
    rig.start_driver("d", &driver);
    let mut agent = rig.agent(&[("d", &["s1"])]);
    for sequence in 1..=20 {
        let kmh = if sequence % 2 == 0 { 50 } else { 80 };
        let ack = rig.tell(&mut agent, "s1", sequence, kmh);
        assert_eq!(ack.result(), AckResult::Applied, "{ack:?}");
        rig.run(&mut agent, 230);
        assert_eq!(driver.shows("s1"), Some(speed(kmh)));
        rig.run(&mut agent, 400 + sequence * 37 % 500);
    }
    assert_eq!(driver.changes.lock().unwrap().len(), 20);
}

/// AC11: two of five signs have failed. The driver has time for the others.
#[test]
fn signs_that_fail_do_not_keep_others_from_an_answer() {
    let rig = Rig::new();
    let ids = ["s1", "s2", "s3", "s4", "s5"];
    let mut driver = Slow::new(200, &ids, Some(120));
    driver.dead = vec!["s4", "s5"];
    rig.start_driver("d", &driver);
    let mut agent = rig.agent(&[("d", &ids)]);
    for dead in ["s4", "s5"] {
        driver.set(dead, None);
    }
    rig.run(&mut agent, 1_000);
    for sequence in 1..=20 {
        let kmh = if sequence % 2 == 0 { 50 } else { 80 };
        let ack = rig.tell(&mut agent, "s1", sequence, kmh);
        assert_eq!(ack.result(), AckResult::Applied, "{ack:?}");
        rig.run(&mut agent, 730);
    }
}

struct NoDetectors;

impl Detectors for NoDetectors {
    fn read(&mut self, _: &DeviceId) -> Option<Reading> {
        None
    }
}

/// AC12: a plan for a cabinet with twelve signs whose driver takes 240 ms for each, as the
/// contract allows. The session with the site stays, and every answer arrives.
#[test]
fn a_slow_driver_costs_no_session() {
    let rig = Rig::new();
    let ids: Vec<String> = (1..=12).map(|n| format!("s{n}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let driver = Slow::new(240, &ids, Some(120));
    rig.start_driver("d", &driver);
    let (agent, drivers) = rig.config(&[("d", &ids)]);
    let config = FieldConfig {
        agent,
        stations: Default::default(),
        sites: [("a".into(), vec![rig.server.clone()])].into(),
        tls: None,
        state: rig.dir.join("state"),
        buffer: Duration::from_secs(3_600),
    };
    let signs = RemoteSigns::start(drivers, rig.clock.clone()).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let started = host::start(config, signs, Box::new(NoDetectors), rig.clock.clone());
        let (handle, runner) = started.unwrap();
        let mut events = handle.events().unwrap();
        tokio::spawn(runner.run());
        // The gateway.
        let (sender, mut inbox) = tokio::sync::mpsc::channel::<Incoming>(1_000);
        let link = LinkConfig {
            id: 0,
            server: rig.server.clone(),
            name: "gateway".into(),
            subjects: vec![subject::hello("*"), subject::ack("*")],
            tls: None,
        };
        let link = Link::open(link, rig.clock.clone(), sender);
        let (mut acks, mut sent) = (Vec::new(), false);
        let end = rig.now() + Duration::from_secs(12);
        while rig.now() < end && acks.len() < ids.len() {
            tokio::select! {
                Some(message) = inbox.recv() => {
                    if message.subject == subject::hello("fp1") {
                        let session = Hello::decode(message.payload).unwrap().session;
                        let welcome = Welcome { node_id: "a1".into(), session, settles_unknown: true };
                        link.send(subject::welcome("fp1"), welcome.encode_to_vec());
                    } else {
                        acks.push(CommandAck::decode(message.payload).unwrap());
                    }
                }
                Ok(event) = events.recv() => match event {
                    FieldEvent::Session(_, true) if !sent => {
                        sent = true;
                        for (sequence, id) in (1..).zip(&ids) {
                            let command = rig.command(id, sequence, 60);
                            link.send(subject::command("fp1"), command.encode_to_vec());
                        }
                    }
                    FieldEvent::Session(_, up) => panic!("the session came and went: {up}"),
                    _ => {}
                },
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
        let applied = acks.iter().filter(|ack| ack.result() == AckResult::Applied);
        assert_eq!(applied.count(), ids.len(), "{acks:?}");
    });
}
