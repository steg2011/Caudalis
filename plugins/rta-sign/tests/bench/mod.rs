//! A driver and simulated controllers, on a line in memory or on TCP.
#![allow(dead_code, clippy::unwrap_used)]

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_host::{Clock, SystemClock};
use caudalis_plugin_sdk::{Controller as _, TestSign};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{Now, Timestamp, Uptime};
use caudalis_rta_controller::{Controller, ControllerConfig, Face, Model};
use caudalis_rta_sign::{Kind, Line, SignConfig, Station, StationConfig};

/// Moves only when somebody waits.
#[derive(Default)]
pub struct TestClock(AtomicU64);

impl TestClock {
    pub fn pass(&self, time: Duration) {
        let ms = u64::try_from(time.as_millis()).unwrap();
        self.0.fetch_add(ms, Ordering::Relaxed);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Now {
        let ms = 1_000 + self.0.load(Ordering::Relaxed);
        Now {
            // 26 December 2026.
            wall: Timestamp::from_millis(1_798_243_200_000 + ms),
            uptime: Uptime::from_millis(ms),
        }
    }
}

/// What happens to the next piece of the line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Harm {
    None,
    Lost,
    Damaged(u8),
    Cut(u8),
    Twice,
    /// It comes with the next piece.
    Late,
}

fn crc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = crc << 1 ^ if crc >> 15 == 1 { 0x1021 } else { 0 };
        }
    }
    crc
}

/// A line to a controller in memory.
pub struct Memory {
    pub controller: Controller,
    pub clock: Arc<TestClock>,
    pub harm: Vec<Harm>,
    pub gone: bool,
    /// It acknowledges a command to display a frame, and displays this one.
    pub shows_instead: Option<u8>,
    /// Every packet that the driver has sent.
    pub sent: Vec<Vec<u8>>,
    inbox: Vec<u8>,
    late: Vec<u8>,
}

impl Memory {
    fn harm(&mut self, mut bytes: Vec<u8>) -> Vec<u8> {
        if bytes.is_empty() {
            return bytes;
        }
        let harm = self.harm.pop().unwrap_or(Harm::None);
        let mut out = std::mem::take(&mut self.late);
        let at = |n: u8, bytes: &[u8]| usize::from(n) % bytes.len();
        match harm {
            Harm::None => out.extend(bytes),
            Harm::Lost => {}
            Harm::Damaged(n) => {
                let at = at(n, &bytes);
                bytes[at] ^= 1 << (n % 7);
                out.extend(bytes);
            }
            Harm::Cut(n) => out.extend(&bytes[..at(n, &bytes)]),
            Harm::Twice => {
                out.extend(&bytes);
                out.extend(bytes);
            }
            Harm::Late => {
                self.late = bytes;
            }
        }
        out
    }
}

impl Line for Memory {
    fn send(&mut self, bytes: &[u8], _: Duration) -> io::Result<()> {
        if self.gone {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        self.sent.push(bytes.to_vec());
        let mut bytes = bytes.to_vec();
        if let (Some(frame), b"0E") = (self.shows_instead, &bytes[8..10]) {
            bytes.splice(12..14, format!("{frame:02X}").into_bytes());
            let end = bytes.len() - 5;
            let sum = format!("{:04X}", crc(&bytes[..end])).into_bytes();
            bytes.splice(end..end + 4, sum);
        }
        let bytes = self.harm(bytes);
        self.clock.pass(Duration::from_millis(1));
        let answer = self.controller.receive(self.clock.now(), &bytes);
        let answer = self.harm(answer);
        self.inbox.extend(answer);
        Ok(())
    }

    fn receive(&mut self, within: Duration) -> io::Result<Vec<u8>> {
        if self.inbox.is_empty() {
            self.clock.pass(within.max(Duration::from_millis(1)));
        }
        Ok(std::mem::take(&mut self.inbox))
    }

    fn reset(&mut self) {
        self.inbox.clear();
    }
}

/// Sign 1 is a message sign, 2 a lane use sign, 3 a variable speed sign.
pub const SIGNS: [&str; 3] = ["message1", "lane1", "speed1"];

pub fn controller() -> Controller {
    let config = ControllerConfig {
        address: 2,
        broadcast: None,
        seed_offset: 0x22,
        password_offset: 0x5A5A,
        signs: vec![
            Model::Vms {
                lines: 3,
                columns: 18,
            },
            Model::Lums {
                rows: 48,
                columns: 48,
            },
            Model::Vss {
                rows: 32,
                columns: 40,
            },
        ],
        session_timeout: Duration::from_secs(120),
    };
    Controller::new(config, 7)
}

pub fn station_config() -> StationConfig {
    let kinds = [
        Kind::Message {
            lines: 3,
            columns: 18,
        },
        Kind::Lane {
            rows: 48,
            columns: 48,
        },
        Kind::Speed {
            rows: 32,
            columns: 40,
        },
    ];
    let signs = (1..).zip(kinds).zip(SIGNS);
    let signs = signs.map(|((number, kind), device)| (device.into(), SignConfig { number, kind }));
    let config = StationConfig {
        address: 2,
        seed_offset: 0x22,
        password_offset: 0x5A5A,
        frames: 1..=60,
        answer_within: Duration::from_millis(20),
        signs: signs.collect(),
    };
    config.check().unwrap();
    config
}

pub struct Bench {
    pub station: Station<Memory>,
    pub clock: Arc<TestClock>,
}

impl Bench {
    pub fn new() -> Self {
        Self::with(controller(), station_config())
    }

    pub fn with(controller: Controller, config: StationConfig) -> Self {
        let clock = Arc::new(TestClock::default());
        let line = Memory {
            controller,
            clock: clock.clone(),
            harm: Vec::new(),
            gone: false,
            shows_instead: None,
            sent: Vec::new(),
            inbox: Vec::new(),
            late: Vec::new(),
        };
        let station = Station::new(config, line, clock.clone());
        Self { station, clock }
    }

    /// The driver stops, and another one starts at the same controller.
    pub fn restart_driver(self) -> Self {
        let mut station = self.station;
        let empty = std::mem::replace(&mut station.line().controller, controller());
        let clock = self.clock;
        let line = Memory {
            controller: empty,
            clock: clock.clone(),
            harm: Vec::new(),
            gone: false,
            shows_instead: None,
            sent: Vec::new(),
            inbox: Vec::new(),
            late: Vec::new(),
        };
        let station = Station::new(station_config(), line, clock.clone());
        Self { station, clock }
    }

    pub fn until(&self) -> Uptime {
        self.clock.now().uptime + Duration::from_millis(180)
    }

    pub fn show(&mut self, sign: &str, value: &OutputValue) -> Result<(), String> {
        let until = self.until();
        let shown = self.station.show(&sign.into(), value, until);
        shown.map_err(|refused| refused.0)
    }

    pub fn poll(&mut self) -> Result<(), String> {
        let until = self.until();
        self.station.poll(until).map_err(|refused| refused.0)
    }

    pub fn face(&mut self, sign: &str) -> Face {
        let number = SIGNS.iter().position(|s| *s == sign).unwrap() + 1;
        let now = self.clock.now();
        let controller = &self.station.line().controller;
        controller.face(number.try_into().unwrap(), now).unwrap()
    }

    /// What the driver says of a sign: what it shows, and whether it works.
    pub fn said(&self, sign: &str) -> (Option<OutputValue>, bool) {
        let mut signs = self.station.signs().into_iter();
        let sign = signs.find(|s| s.device.as_str() == sign).unwrap();
        (sign.shows, sign.healthy)
    }
}

pub fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

pub fn lane(state: LaneState) -> OutputValue {
    Value::Lane(state.into()).into()
}

pub fn text(text: &str) -> OutputValue {
    Value::Text(text.to_owned()).into()
}

/// Things that each sign can show.
pub fn values(sign: &str) -> Vec<OutputValue> {
    let mut values = vec![OutputValue::blank()];
    if sign == "message1" {
        let texts = [
            "COLLISION AHEAD",
            "LEFT LANE CLOSED AHEAD EXIT NOW",
            "HAZARD",
        ];
        values.extend(texts.map(text));
        return values;
    }
    values.extend((1..=13).map(|tens| speed(tens * 10)));
    if sign == "lane1" {
        let states = [
            LaneState::Closed,
            LaneState::Open,
            LaneState::MergeLeft,
            LaneState::MergeRight,
        ];
        values.extend(states.map(lane));
    }
    values
}

pub fn conformance_signs() -> Vec<TestSign> {
    let test = |device: &str, values| TestSign {
        device: device.into(),
        values,
    };
    vec![
        test("message1", [text("TEST 1"), text("TEST 2")]),
        test("lane1", [lane(LaneState::Closed), speed(60)]),
        test("speed1", [speed(50), speed(80)]),
    ]
}

/// A controller on TCP, for as long as the program runs.
pub fn serve() -> (SocketAddr, Arc<Mutex<Controller>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let controller = Arc::new(Mutex::new(controller()));
    let served = controller.clone();
    std::thread::spawn(move || {
        let clock = SystemClock::new().unwrap();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream.set_nodelay(true).unwrap();
            let mut bytes = [0; 512];
            while let Ok(read @ 1..) = stream.read(&mut bytes) {
                let answer = served.lock().unwrap().receive(clock.now(), &bytes[..read]);
                if stream.write_all(&answer).is_err() {
                    break;
                }
            }
        }
    });
    (at, controller)
}
