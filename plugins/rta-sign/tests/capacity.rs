//! Spec 042, A7: how many sign controllers on the network one field processor can carry. The agent and the driver run as they
//! would in a cabinet, as processes of their own, between a bus and simulated controllers on TCP that take their time.
//!
//! It measures and asserts nothing but that all signs do as they are told. `just capacity` runs it.
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, Incoming, Link, LinkConfig, SystemClock, random, subject};
use caudalis_integration::{Docker, NATS_IMAGE};
use caudalis_proto::Message;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    self, AckResult, CommandAck, Hello, SourceClass, StateReport, Welcome,
};
use caudalis_rta_controller::{Controller, ControllerConfig, Model};
use tokio::sync::mpsc;

/// How long a real controller may take for an answer, over the network and in itself.
const TAKES: Duration = Duration::from_millis(10);
const LOOK: Duration = Duration::from_secs(5);

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// Seconds of a processor used, resident memory in MB, and threads.
fn uses(process: &Killed) -> (f64, u64, u64) {
    let id = process.0.id();
    let stat = fs::read_to_string(format!("/proc/{id}/stat")).unwrap();
    let after = stat.rsplit(')').next().unwrap();
    let numbers: Vec<&str> = after.split_whitespace().collect();
    let ticks: f64 = numbers[11].parse::<f64>().unwrap() + numbers[12].parse::<f64>().unwrap();
    let status = fs::read_to_string(format!("/proc/{id}/status")).unwrap();
    let of = |key: &str| {
        let line = status.lines().find(|line| line.starts_with(key)).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    };
    (ticks / 100.0, of("VmRSS:") / 1_024, of("Threads:"))
}

/// A controller with one speed sign.
fn serve(takes: Duration) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let config = ControllerConfig {
        address: 2,
        broadcast: None,
        seed_offset: 0x22,
        password_offset: 0x5A5A,
        signs: vec![Model::Vss {
            rows: 32,
            columns: 40,
        }],
        session_timeout: Duration::from_secs(120),
    };
    std::thread::spawn(move || {
        let clock = SystemClock::new().unwrap();
        let mut controller = Controller::new(config, random());
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream.set_nodelay(true).unwrap();
            let mut buffer = [0; 4_096];
            while let Ok(length @ 1..) = stream.read(&mut buffer) {
                let answer = controller.receive(clock.now(), &buffer[..length]);
                std::thread::sleep(takes);
                if stream.write_all(&answer).is_err() {
                    break;
                }
            }
        }
    });
    at
}

async fn measure(count: usize, nats: &str, page: &mut String) {
    let id = random();
    let folder = std::env::temp_dir().join(format!("caudalis-capacity-{id:x}"));
    fs::create_dir_all(&folder).unwrap();
    let signs: Vec<String> = (1..=count).map(|n| format!("c{id:x}n{n}")).collect();
    let mut controllers = String::new();
    let mut agent = format!(
        "field-processor fp1\nstate {0}/state\ncabinet-socket {0}/cabinet\nhealth 127.0.0.1:0\nno-tls\n\
         site a {nats}\ncabinet-bus {nats}\ndriver rta {1}\n",
        folder.display(),
        signs.join(" ")
    );
    for sign in &signs {
        let at = serve(TAKES);
        writeln!(
            controllers,
            "controller {at} 02 22 5A5A 1 60\nsign {sign} 1 speed 32 40"
        )
        .unwrap();
        writeln!(agent, "device {sign} speed 100").unwrap();
    }
    let (rta, fp) = (folder.join("rta.conf"), folder.join("fp.conf"));
    fs::write(&rta, controllers).unwrap();
    fs::write(&fp, agent).unwrap();

    let clock = Arc::new(SystemClock::new().unwrap());
    let (sender, mut inbox) = mpsc::channel::<Incoming>(10_000);
    let config = LinkConfig {
        id: 1,
        server: nats.to_owned(),
        name: "site".into(),
        subjects: vec!["field.fp1.*".into()],
        tls: None,
    };
    let site = Link::open(config, clock.clone(), sender);
    let mut program = Command::new(env!("CARGO_BIN_EXE_caudalis-rta-sign"));
    program
        .env("CAUDALIS_DRIVER", "rta")
        .env("CAUDALIS_BUS", nats)
        .env("CAUDALIS_NO_TLS", "1")
        .env("CAUDALIS_CONTROLLERS", &rta);
    let driver = Killed(program.spawn().unwrap());
    let beside = std::path::Path::new(env!("CARGO_BIN_EXE_caudalis-rta-sign"))
        .with_file_name("caudalis-fp-agent");
    let log = fs::File::create(folder.join("log")).unwrap();
    let agent = Killed(
        Command::new(beside)
            .arg(&fp)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );

    let mut sequence = 0;
    let mut healthy = 0;
    let settled = clock.now().uptime + Duration::from_secs(20);
    // Until every sign is well.
    let answer = |message: &Incoming| {
        if message.subject.ends_with("hello") {
            let hello = Hello::decode(message.payload.clone()).unwrap();
            let welcome = Welcome {
                node_id: "a1".into(),
                session: hello.session,
                settles_unknown: true,
            };
            site.send(subject::welcome("fp1"), welcome.encode_to_vec());
        }
    };
    while healthy < count && clock.now().uptime < settled {
        let Ok(Some(message)) = tokio::time::timeout(Duration::from_secs(5), inbox.recv()).await
        else {
            break;
        };
        answer(&message);
        if message.subject.ends_with("report") {
            let report = StateReport::decode(message.payload).unwrap();
            if report.snapshot {
                healthy = report.devices.iter().filter(|d| !d.faulty).count();
            }
        }
    }
    // At rest.
    let before = (uses(&driver), uses(&agent), clock.now().uptime);
    while clock.now().uptime.since(before.2) < LOOK {
        if let Ok(Some(message)) =
            tokio::time::timeout(Duration::from_millis(100), inbox.recv()).await
        {
            answer(&message);
        }
    }
    let after = (uses(&driver), uses(&agent));
    let load = |a: f64, b: f64| (b - a) / LOOK.as_secs_f64() * 100.0;
    // A plan for all of them at once, five times.
    let mut worst = Duration::ZERO;
    let mut applied = 0;
    let busy = uses(&driver).0 + uses(&agent).0;
    let busy_at = clock.now().uptime;
    for kmh in [40, 60, 80, 40, 60] {
        sequence += 1;
        let start = clock.now();
        for sign in &signs {
            let command = field::Command {
                device_id: sign.clone(),
                epoch: Some(1),
                sequence: Some(sequence),
                expires_at_ms: Some(start.wall.as_millis() + 10_000),
                source_class: Some(SourceClass::Operator.into()),
                value: Some(Value::SpeedKmh(kmh).into()),
                ..field::Command::default()
            };
            site.send(subject::command("fp1"), command.encode_to_vec());
        }
        let mut acks = 0;
        while acks < count && clock.now().uptime.since(start.uptime) < Duration::from_secs(12) {
            let Ok(Some(message)) =
                tokio::time::timeout(Duration::from_secs(2), inbox.recv()).await
            else {
                break;
            };
            answer(&message);
            if message.subject.ends_with("ack") {
                let ack = CommandAck::decode(message.payload).unwrap();
                acks += 1;
                applied += usize::from(ack.result() == AckResult::Applied);
            }
        }
        worst = worst.max(clock.now().uptime.since(start.uptime));
    }
    let busy = (uses(&driver).0 + uses(&agent).0 - busy)
        / clock.now().uptime.since(busy_at).as_secs_f64()
        * 100.0;
    writeln!(
        page,
        "{count:>7} | {healthy:>5} | driver {:>5.1} % {:>3} MB {:>3} threads | agent {:>4.1} % {:>3} MB | all told {:>6} ms, {:>4.0} % meanwhile, {applied} of {}",
        load(before.0.0, after.0.0), after.0.1, after.0.2,
        load(before.1.0, after.1.0), after.1.1,
        worst.as_millis(), busy, count * 5,
    )
    .unwrap();
    assert_eq!(applied, count * 5, "{page}");
    drop((agent, driver));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
#[ignore = "it measures"]
fn how_many_controllers_one_field_processor_can_carry() {
    let docker = Docker::new();
    let counts = std::env::var("CAUDALIS_COUNTS").unwrap_or("16 32 64 128 250".into());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut page = String::new();
    for (n, count) in counts.split_whitespace().enumerate() {
        let machine = format!("nats{n}");
        docker.run(&machine, NATS_IMAGE, &["--addr", "0.0.0.0"]);
        let bus = format!("{}:4222", docker.address(&machine));
        runtime.block_on(measure(count.parse().unwrap(), &bus, &mut page));
        docker.kill(&machine);
    }
    writeln!(std::io::stdout(), "\n{page}").unwrap();
}
