//! Field processors by the thousand, for the storm (spec 018, A3).
//!
//! Each has the sessions and links of the real program, and sends what that sends. It has no
//! agent and no signs. They run in programs of their own, because one may not open enough
//! connections, and pass through proxies there that can cut them all.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use caudalis_fp_agent::{MAX_PATIENCE, SessionStep, SiteSession};
use caudalis_host::{Clock, Incoming, Link, LinkConfig, SystemClock, Tls, random, subject};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    DeviceReport, Hello, Measurement, Shown, Slots, StateReport, Telemetry, Welcome,
};
use caudalis_proto::{FieldProcessorId, Message, Now, Uptime};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use crate::{Links, NODES, Pki};

/// The machine that all of them are on, for the proxies, and whose certificate they share.
pub const CROWD: &str = "crowd";
/// As often as the real program.
const TICK: Duration = Duration::from_millis(20);
const REPORT_EVERY: Duration = Duration::from_secs(5);
const MEASURE_EVERY: Duration = Duration::from_secs(10);
/// How many share a task and an inbox.
const SHARD: usize = 50;
/// How many one program can have. Each has six files open for its two sites, and one more for every
/// time that it tries to connect while the ways are cut. A program may have 20,000.
pub const PER_PROGRAM: usize = 1_250;

/// One of them. It has one sign and one detector station.
pub fn field(number: usize) -> FieldProcessorId {
    FieldProcessorId::new(format!("crowd{number}"))
}

pub fn sign(number: usize) -> String {
    format!("crowd-sign{number}")
}

pub fn station(number: usize) -> String {
    format!("crowd-station{number}")
}

/// One session that began or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub at: Uptime,
    pub field: usize,
    /// 0 or 1.
    pub site: usize,
    pub up: bool,
}

/// The programs with the crowd. They end when this is dropped.
pub struct Crowd {
    programs: Vec<(Child, ChildStdin)>,
    readers: Vec<JoinHandle<()>>,
    changes: Arc<Mutex<Vec<Change>>>,
}

impl Crowd {
    /// Starts `count` field processors, each with a session with each of these sites. `servers` says
    /// where the bus server of each node is.
    pub fn start(
        count: usize,
        sites: &[&str],
        pki: &Pki,
        servers: &BTreeMap<&str, String>,
    ) -> Self {
        let mut crowd = Self {
            programs: Vec::new(),
            readers: Vec::new(),
            changes: Arc::default(),
        };
        for first in (0..count).step_by(PER_PROGRAM) {
            let last = count.min(first + PER_PROGRAM);
            let mut program = Command::new(std::env::current_exe().unwrap());
            program.args(["crowd", &first.to_string(), &last.to_string()]);
            program.arg(sites.join(","));
            program.arg(pki.dir());
            // The NATS client reads what the system trusts for each connection, though it does not use
            // it. That takes longer than all the rest, and thousands of them share this machine.
            program.env("SSL_CERT_FILE", pki.dir().join("ca.pem"));
            program.args(NODES.map(|node| servers[node].as_str()));
            let mut program = program
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let output = BufReader::new(program.stdout.take().unwrap());
            let changes = crowd.changes.clone();
            crowd.readers.push(std::thread::spawn(move || {
                for line in output.lines().map_while(Result::ok) {
                    changes.lock().unwrap().push(read_change(&line));
                }
            }));
            let input = program.stdin.take().unwrap();
            crowd.programs.push((program, input));
        }
        crowd
    }

    fn tell(&mut self, what: &str) {
        for (_, input) in &mut self.programs {
            writeln!(input, "{what}").unwrap();
        }
    }

    /// Every way to every node goes silent.
    pub fn cut(&mut self) {
        self.tell("cut");
    }

    /// The ways are back. What was connected is not.
    pub fn mend(&mut self) {
        self.tell("mend");
    }

    /// Every session that began or ended so far.
    pub fn changes(&self) -> Vec<Change> {
        self.changes.lock().unwrap().clone()
    }
}

impl Drop for Crowd {
    fn drop(&mut self) {
        for (mut program, input) in self.programs.drain(..) {
            // They end with their input.
            drop(input);
            let _ = program.wait();
        }
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

fn read_change(line: &str) -> Change {
    let numbers: Vec<u64> = line.split(' ').map(|n| n.parse().unwrap()).collect();
    let [at, field, site, up] = numbers[..] else {
        panic!("not a change: {line}");
    };
    Change {
        at: Uptime::from_millis(at),
        field: field as usize,
        site: site as usize,
        up: up == 1,
    }
}

struct Session {
    field: usize,
    site: usize,
    session: SiteSession,
    link: Option<Link>,
    boot: u64,
    serial: u64,
    report_at: Uptime,
    measure_at: Uptime,
}

/// Runs the program `crowd FIRST LAST SITES PKI SERVER...` until its input ends.
pub fn run_crowd(words: &[String]) {
    let [first, last, sites, pki, servers @ ..] = words else {
        panic!("crowd FIRST LAST SITES PKI SERVER...");
    };
    let sites: Vec<usize> = sites.split(',').map(|s| usize::from(s == "b")).collect();
    let (first, last): (usize, usize) = (first.parse().unwrap(), last.parse().unwrap());
    let tls = |name: &str| {
        let file = |name: String| PathBuf::from(pki).join(name);
        Tls {
            authorities: file("ca.pem".into()),
            certificate: file(format!("{name}.pem")),
            key: file(format!("{name}.key")),
        }
    };
    let tls = tls(&format!("field-{CROWD}"));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new().unwrap());
    let links = Links::default();
    let mut ways = Vec::new();
    for (node, address) in NODES.into_iter().zip(servers) {
        let container = format!("nats-{node}");
        links.set_address(&container, address.clone());
        let way = links.proxy(CROWD, node, &container, 4_222);
        ways.push(runtime.block_on(way).to_string());
    }
    let (said, mut says) = mpsc::unbounded_channel::<Change>();
    std::thread::spawn(move || {
        let mut out = std::io::stdout().lock();
        while let Some(change) = says.blocking_recv() {
            let up = u8::from(change.up);
            let (at, field, site) = (change.at.as_millis(), change.field, change.site);
            if writeln!(out, "{at} {field} {site} {up}").is_err() {
                return;
            }
        }
    });
    let numbers: Vec<usize> = (first..last).collect();
    for shard in numbers.chunks(SHARD) {
        let shard = shard.to_vec();
        let (clock, tls, ways, said) = (clock.clone(), tls.clone(), ways.clone(), said.clone());
        let sites = sites.clone();
        runtime.spawn(async move { run_shard(&shard, &sites, clock, tls, &ways, &said).await });
    }
    for line in std::io::stdin().lines() {
        match line.unwrap().as_str() {
            "cut" => links.set_cut(&[CROWD], &NODES, true),
            "mend" => links.close(&[CROWD], &NODES),
            other => panic!("{other}"),
        }
    }
    runtime.shutdown_background();
}

async fn run_shard(
    fields: &[usize],
    sites: &[usize],
    clock: Arc<dyn Clock>,
    tls: Tls,
    ways: &[String],
    said: &mpsc::UnboundedSender<Change>,
) {
    let now = clock.now().uptime;
    let (inbox, mut received) = mpsc::channel::<Incoming>(4_096);
    let mut sessions = Vec::new();
    for field in fields {
        let boot = random();
        for site in sites {
            sessions.push(Session {
                field: *field,
                site: *site,
                session: SiteSession::new(2, now),
                link: None,
                boot,
                serial: 0,
                report_at: now,
                measure_at: now + Duration::from_millis(random() % 10_000),
            });
        }
    }
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                // Read once for all. It is a file.
                let now = clock.now();
                for (index, session) in sessions.iter_mut().enumerate() {
                    session.on_tick(index, now, &clock, &tls, ways, &inbox, said);
                }
            }
            Some(message) = received.recv() => {
                // The upper half of a session's number says which it is.
                let session = &mut sessions[(message.link >> 32) as usize];
                if message.subject.ends_with(".welcome") {
                    let welcome = Welcome::decode(message.payload).unwrap();
                    session.on_welcome(&clock, welcome.session, said);
                }
            }
        }
    }
}

impl Session {
    fn say(&self, at: Uptime, up: bool, said: &mpsc::UnboundedSender<Change>) {
        let (field, site) = (self.field, self.site);
        // Nobody listens any more once the program ends.
        let _ = said.send(Change {
            at,
            field,
            site,
            up,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn on_tick(
        &mut self,
        index: usize,
        now: Now,
        clock: &Arc<dyn Clock>,
        tls: &Tls,
        ways: &[String],
        inbox: &mpsc::Sender<Incoming>,
        said: &mpsc::UnboundedSender<Change>,
    ) {
        let next = || ((index as u64) << 32) | (random() >> 32);
        let steps = self.session.on_tick(now.uptime, random(), next);
        let up = self.session.up().is_some();
        if steps.is_empty() && !(up && now.uptime >= self.report_at.min(self.measure_at)) {
            return;
        }
        let id = field(self.field);
        for step in steps {
            match step {
                SessionStep::Open(server, number) => {
                    let link = LinkConfig {
                        id: number,
                        server: ways[2 * self.site + server].clone(),
                        name: format!("field processor {id}"),
                        subjects: vec![subject::command(&id), subject::welcome(&id)],
                        tls: Some(tls.clone()),
                    };
                    self.link = Some(Link::open_within(
                        link,
                        MAX_PATIENCE,
                        clock.clone(),
                        inbox.clone(),
                    ));
                }
                SessionStep::Hello(session) => {
                    self.send(subject::hello(&id), &Hello { session });
                }
                SessionStep::Down => self.say(now.uptime, false, said),
                SessionStep::Close => self.link = None,
            }
        }
        if !up {
            return;
        }
        if now.uptime >= self.report_at {
            self.report(now.uptime);
        }
        if now.uptime >= self.measure_at {
            self.measure_at = now.uptime + MEASURE_EVERY;
            let measured = Measurement {
                station_id: station(self.field),
                round: now.wall.as_millis() / 10_000,
                vehicles: 50,
                speed_kmh: 98,
                occupancy_permille: 80,
            };
            let telemetry = Telemetry {
                field_processor_id: id.to_string(),
                measurements: vec![measured],
                boot: self.boot,
                sent_at_ms: now.wall.as_millis(),
                ..Telemetry::default()
            };
            self.send(subject::telemetry(&id), &telemetry);
        }
    }

    fn on_welcome(
        &mut self,
        clock: &Arc<dyn Clock>,
        session: u64,
        said: &mpsc::UnboundedSender<Change>,
    ) {
        let now = clock.now();
        if !self.session.on_welcome(now.uptime, session) {
            return;
        }
        self.say(now.uptime, true, said);
        // As the agent does whenever a site connects.
        self.report(now.uptime);
        let shown = Shown {
            device_id: sign(self.field),
            index: 1,
            at_ms: 1,
            output: Some(Value::SpeedKmh(100).into()),
            ..Shown::default()
        };
        let id = field(self.field);
        let telemetry = Telemetry {
            field_processor_id: id.to_string(),
            shown: vec![shown],
            boot: self.boot,
            sent_at_ms: now.wall.as_millis(),
            ..Telemetry::default()
        };
        self.send(subject::telemetry(&id), &telemetry);
    }

    fn report(&mut self, now: Uptime) {
        self.report_at = now + REPORT_EVERY;
        self.serial += 1;
        let id = field(self.field);
        let device = DeviceReport {
            device_id: sign(self.field),
            output: Some(Value::SpeedKmh(100).into()),
            slots: Some(Slots::default()),
            ..DeviceReport::default()
        };
        let report = StateReport {
            field_processor_id: id.to_string(),
            revision: 1,
            snapshot: true,
            devices: vec![device],
            serial: self.serial,
            boot: self.boot,
            started_at_ms: 1,
            ..StateReport::default()
        };
        self.send(subject::report(&id), &report);
    }

    fn send(&self, subject: String, message: &impl Message) {
        if let Some(link) = &self.link {
            link.send(subject, message.encode_to_vec());
        }
    }
}
