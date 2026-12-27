//! Spec 007: a field processor agent and the sample driver in a process of its own, on a
//! real bus.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command as Program};
use std::sync::Arc;
use std::time::Duration;

use caudalis_fp_agent::{
    Agent, AgentConfig, DeviceConfig, DeviceKind, DriversConfig, RemoteSigns, StateFile,
};
use caudalis_host::{Clock, SystemClock, random};
use caudalis_integration::{Docker, NATS_IMAGE};
use caudalis_plugin_sdk::{TestSign, check_driver_at};
use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, Command, CommandAck, OutputValue, SourceClass};

const SIGNS: [&str; 2] = ["s1", "s2"];

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

struct Cabinet {
    _docker: Docker,
    server: String,
    dir: PathBuf,
    clock: Arc<SystemClock>,
}

impl Cabinet {
    fn new() -> Self {
        let docker = Docker::new();
        docker.run("nats", NATS_IMAGE, &["--addr", "0.0.0.0"]);
        let dir = std::env::temp_dir().join(format!("caudalis-cabinet-{:x}", random()));
        fs::create_dir_all(dir.join("signs")).unwrap();
        Self {
            server: format!("{}:4222", docker.address("nats")),
            _docker: docker,
            dir,
            clock: Arc::new(SystemClock::new().unwrap()),
        }
    }

    fn driver(&self) -> Killed {
        let mut program = Program::new(env!("CARGO_BIN_EXE_caudalis-sample-sign"));
        program
            .env("CAUDALIS_DRIVER", "sample")
            .env("CAUDALIS_BUS", &self.server)
            .env("CAUDALIS_NO_TLS", "1")
            .env("CAUDALIS_DEVICES", SIGNS.join(","))
            .env("CAUDALIS_SIGNS", self.dir.join("signs"));
        Killed(program.spawn().unwrap())
    }

    fn agent(&self) -> Agent<RemoteSigns, StateFile> {
        let devices = SIGNS.map(DeviceId::new);
        let drivers = DriversConfig {
            server: self.server.clone(),
            tls: None,
            drivers: [("sample".into(), devices.clone().into())].into(),
            shared: Default::default(),
            stations: Default::default(),
        };
        let device = DeviceConfig {
            kind: DeviceKind::Speed,
            default: speed(120),
            fallback: None,
        };
        let config = AgentConfig {
            id: "fp1".into(),
            devices: devices.map(|id| (id, device.clone())).into(),
            expiry_tolerance: Duration::ZERO,
            algorithm_timeout: Duration::from_secs(60),
            claim_hold: Duration::from_secs(60),
            snapshot_every: Duration::from_secs(5),
            shared: Default::default(),
            most: caudalis_fp_agent::MOST_DEVICES,
        };
        let signs = RemoteSigns::start(drivers, self.clock.clone()).unwrap();
        let state = StateFile(self.dir.join("state"));
        Agent::start(config, signs, state, random(), self.clock.now()).unwrap()
    }

    fn shows(&self, sign: &str) -> String {
        fs::read_to_string(self.dir.join("signs").join(sign)).unwrap_or_default()
    }

    /// Lets the agent run until something holds, for at most five seconds.
    fn until(
        &self,
        agent: &mut Agent<RemoteSigns, StateFile>,
        mut done: impl FnMut(&mut Agent<RemoteSigns, StateFile>) -> bool,
    ) {
        let end = self.clock.now().uptime + Duration::from_secs(5);
        while !done(agent) {
            assert!(self.clock.now().uptime < end, "not within five seconds");
            agent.on_tick(self.clock.now().uptime);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Which signs the agent reports as faulty.
    fn faulty(&self, agent: &mut Agent<RemoteSigns, StateFile>) -> Vec<String> {
        agent.on_connect(self.clock.now().uptime, "a".into(), true);
        let report = agent.take_report(self.clock.now().uptime).unwrap();
        let faulty = report.devices.into_iter().filter(|device| device.faulty);
        faulty.map(|device| device.device_id).collect()
    }

    fn command(
        &self,
        agent: &mut Agent<RemoteSigns, StateFile>,
        sign: &str,
        sequence: u64,
        kmh: u32,
    ) -> CommandAck {
        let now = self.clock.now().wall;
        let command = Command {
            epoch: Some(1),
            sequence: Some(sequence),
            expires_at_ms: Some((now + Duration::from_secs(10)).as_millis()),
            source_class: Some(SourceClass::Operator.into()),
            device_id: sign.into(),
            value: Some(speed(kmh)),
            ..Command::default()
        };
        agent.on_command(now, &command)
    }
}

impl Drop for Cabinet {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// AC3, AC4 and AC5.
#[test]
fn inv_14_15_33_a_driver_in_a_process_of_its_own() {
    let cabinet = Cabinet::new();
    let driver = cabinet.driver();
    let mut agent = cabinet.agent();
    // INV-33: it has nothing saved, and no site has said anything yet.
    assert_eq!(cabinet.shows("s1"), "blank");

    let ack = cabinet.command(&mut agent, "s1", 1, 50);
    assert_eq!(ack.result(), AckResult::Applied, "{ack:?}");
    let ack = cabinet.command(&mut agent, "s2", 1, 60);
    assert_eq!(ack.result(), AckResult::Applied, "{ack:?}");
    assert_eq!(
        [cabinet.shows("s1"), cabinet.shows("s2")],
        ["speed 50", "speed 60"]
    );
    // INV-14.
    let ack = cabinet.command(&mut agent, "s1", 2, 55);
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert!(ack.detail.contains("no face for 55 km/h"), "{ack:?}");
    assert_eq!(cabinet.shows("s1"), "speed 50");
    cabinet.until(&mut agent, |agent| cabinet.faulty(agent).is_empty());

    // The driver dies, and meanwhile one sign goes dark.
    drop(driver);
    fs::remove_file(cabinet.dir.join("signs/s2")).unwrap();
    cabinet.until(&mut agent, |agent| cabinet.faulty(agent) == SIGNS);
    let ack = cabinet.command(&mut agent, "s1", 3, 80);
    assert_eq!(ack.result(), AckResult::ControllerRejected);
    assert!(ack.detail.contains("the driver is not running"), "{ack:?}");
    let changed = || {
        fs::metadata(cabinet.dir.join("signs/s1"))
            .unwrap()
            .modified()
    };
    let before = changed().unwrap();
    let driver = cabinet.driver();
    cabinet.until(&mut agent, |agent| cabinet.faulty(agent).is_empty());
    assert_eq!(
        [cabinet.shows("s1"), cabinet.shows("s2")],
        ["speed 50", "speed 60"]
    );

    // INV-15: the agent stops and starts, and does not touch what is right.
    drop(agent);
    let mut agent = cabinet.agent();
    assert_eq!(agent.output("s1"), Some(&speed(50)));
    cabinet.until(&mut agent, |agent| cabinet.faulty(agent).is_empty());
    assert_eq!(cabinet.shows("s2"), "speed 60");
    assert_eq!(changed().unwrap(), before);
    drop(driver);
}

/// AC8.
#[test]
fn the_sample_keeps_to_the_contract() {
    let cabinet = Cabinet::new();
    let _driver = cabinet.driver();
    let signs = SIGNS.map(|sign| TestSign {
        device: sign.into(),
        values: [speed(50), speed(80)],
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let clock = cabinet.clock.clone();
    let checked = check_driver_at(cabinet.server.clone(), None, "sample", clock, &signs);
    assert_eq!(runtime.block_on(checked), Vec::<String>::new());
}

/// Spec 010, AC5: whoever forgets the certificates is told, and does not get a driver that
/// believes any bus.
#[test]
fn a_driver_does_not_go_without_tls_by_itself() {
    let output = Program::new(env!("CARGO_BIN_EXE_caudalis-sample-sign"))
        .env("CAUDALIS_DRIVER", "sample")
        .env("CAUDALIS_BUS", "127.0.0.1:1")
        .env("CAUDALIS_DEVICES", "s1")
        .env("CAUDALIS_SIGNS", "/nowhere")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("CAUDALIS_NO_TLS"), "{error}");
}
