//! A driver and simulated signs, on a line in memory or on UDP.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_host::{Clock, SystemClock};
use caudalis_ntcip_controller::{Colours, Controller, ControllerConfig, Face, Model};
use caudalis_ntcip_dms::{Kind, Line, Memory, SignConfig, Station};
use caudalis_plugin_sdk::{Controller as _, TestSign};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{Now, Timestamp, Uptime};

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

/// What happens to the next datagram.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Harm {
    None,
    Lost,
    Damaged(u8),
    Twice,
    /// It comes after the next one.
    Late,
}

/// A line to a sign in memory.
pub struct Wire {
    pub controller: Controller,
    pub clock: Arc<TestClock>,
    pub harm: Vec<Harm>,
    pub gone: bool,
    /// How long the sign takes for an answer.
    pub takes: Duration,
    /// It says that it has done what it was asked to set, and has not.
    pub lies: bool,
    /// Every datagram that the driver has sent.
    pub sent: Vec<Vec<u8>>,
    inbox: VecDeque<Vec<u8>>,
    late: [Vec<Vec<u8>>; 2],
}

impl Wire {
    fn new(controller: Controller, clock: Arc<TestClock>) -> Self {
        Self {
            controller,
            clock,
            harm: Vec::new(),
            gone: false,
            takes: Duration::from_millis(1),
            lies: false,
            sent: Vec::new(),
            inbox: VecDeque::new(),
            late: [Vec::new(), Vec::new()],
        }
    }

    /// `way` is 0 to the sign, and 1 back.
    fn harm(&mut self, way: usize, mut datagram: Vec<u8>) -> Vec<Vec<u8>> {
        let late = std::mem::take(&mut self.late[way]);
        let mut out = match self.harm.pop().unwrap_or(Harm::None) {
            Harm::None => vec![datagram],
            Harm::Lost => Vec::new(),
            // UDP drops most of these. What is left is caught by nobody but the driver and the sign.
            Harm::Damaged(n) => {
                let at = usize::from(n) % datagram.len().min(12);
                datagram[at] ^= 1 << (n % 8);
                vec![datagram]
            }
            Harm::Twice => vec![datagram.clone(), datagram],
            Harm::Late => {
                self.late[way].push(datagram);
                Vec::new()
            }
        };
        out.extend(late);
        out
    }
}

impl Line for Wire {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        if self.gone {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        self.sent.push(datagram.to_vec());
        for datagram in self.harm(0, datagram.to_vec()) {
            self.clock.pass(self.takes);
            let is_set = datagram.contains(&0xA3);
            let answer = if self.lies && is_set {
                // The same request comes back as an answer.
                let at = datagram.iter().position(|byte| *byte == 0xA3).unwrap();
                let mut answer = datagram.clone();
                answer[at] = 0xA2;
                Some(answer)
            } else {
                self.controller.receive(self.clock.now(), &datagram)
            };
            if let Some(answer) = answer {
                let answers = self.harm(1, answer);
                self.inbox.extend(answers);
            }
        }
        Ok(())
    }

    fn receive(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>> {
        let next = self.inbox.pop_front();
        if next.is_none() {
            self.clock.pass(within.max(Duration::from_millis(1)));
        }
        Ok(next)
    }

    fn address(&self) -> Ipv4Addr {
        Ipv4Addr::new(10, 20, 0, 9)
    }
}

pub const SIGNS: [&str; 3] = ["message1", "lane1", "speed1"];

pub fn controller(sign: &str, colours: Colours, busy: Duration) -> Controller {
    let model = match sign {
        "message1" => Model::Vms {
            lines: 3,
            columns: 18,
        },
        "lane1" => Model::Lums {
            rows: 48,
            columns: 48,
        },
        _ => Model::Vss {
            rows: 32,
            columns: 40,
        },
    };
    let config = ControllerConfig {
        model,
        colours,
        community: "secret".into(),
        volatile_messages: 20,
        changeable_messages: 20,
        graphics: 30,
        graphic_block: 500,
        busy,
    };
    Controller::new(config, 7)
}

pub fn sign_config(sign: &str) -> SignConfig {
    let kind = match sign {
        "message1" => Kind::Message {
            lines: 3,
            columns: 18,
        },
        "lane1" => Kind::Lane {
            rows: 48,
            columns: 48,
        },
        _ => Kind::Speed {
            rows: 32,
            columns: 40,
        },
    };
    let config = SignConfig {
        device: sign.into(),
        kind,
        community: "secret".into(),
        memory: Memory::Volatile,
        messages: 1..=18,
        graphics: 1..=18,
        answer_within: Duration::from_millis(20),
    };
    config.check().unwrap();
    config
}

pub struct Bench {
    pub station: Station<Wire>,
    pub clock: Arc<TestClock>,
    pub sign: &'static str,
}

impl Bench {
    /// A sign and a driver that has made itself ready.
    pub fn new(sign: &'static str) -> Self {
        let controller = controller(sign, Colours::Classic, Duration::ZERO);
        let mut bench = Self::with(sign, controller, sign_config(sign));
        bench.prepare();
        bench
    }

    pub fn with(sign: &'static str, controller: Controller, config: SignConfig) -> Self {
        let clock = Arc::new(TestClock::default());
        let line = Wire::new(controller, clock.clone());
        let station = Station::new(config, line, clock.clone(), 7);
        Self {
            station,
            clock,
            sign,
        }
    }

    /// The driver stops, and another one starts at the same sign.
    pub fn restart_driver(self, config: SignConfig) -> Self {
        let mut station = self.station;
        let empty = controller(self.sign, Colours::Classic, Duration::ZERO);
        let controller = std::mem::replace(&mut station.line().controller, empty);
        let clock = self.clock;
        let line = Wire::new(controller, clock.clone());
        Self {
            station: Station::new(config, line, clock.clone(), 8),
            clock,
            sign: self.sign,
        }
    }

    /// What the driver does while nobody asks for anything.
    pub fn prepare(&mut self) {
        for _ in 0..1_000 {
            let until = self.until();
            if self.station.poll(until).is_err() || !self.station.prepare(until) {
                return;
            }
        }
        panic!("the driver is never ready");
    }

    pub fn until(&self) -> Uptime {
        self.clock.now().uptime + Duration::from_millis(180)
    }

    pub fn show(&mut self, value: &OutputValue) -> Result<(), String> {
        let until = self.until();
        let shown = self.station.show(&self.sign.into(), value, until);
        shown.map_err(|refused| refused.0)
    }

    pub fn poll(&mut self) -> Result<(), String> {
        let until = self.until();
        self.station.poll(until).map_err(|refused| refused.0)
    }

    pub fn face(&mut self) -> Face {
        let now = self.clock.now();
        self.station.line().controller.face(now)
    }

    pub fn controller(&mut self) -> &mut Controller {
        &mut self.station.line().controller
    }

    /// How many datagrams it has sent.
    pub fn sent(&mut self) -> usize {
        self.station.line().sent.len()
    }

    /// What the driver says of the sign: what it shows, and whether it works.
    pub fn said(&self) -> (Option<OutputValue>, bool) {
        let [sign] = &self.station.signs()[..] else {
            panic!("one sign");
        };
        (sign.shows.clone(), sign.healthy)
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

/// A sign on UDP, for as long as the program runs.
pub fn serve(sign: &str) -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = socket.local_addr().unwrap();
    let controller = controller(sign, Colours::Classic, Duration::from_millis(2));
    let controller = Mutex::new(controller);
    std::thread::spawn(move || {
        let clock = SystemClock::new().unwrap();
        let mut bytes = vec![0; 65_535];
        while let Ok((read, from)) = socket.recv_from(&mut bytes) {
            let mut controller = controller.lock().unwrap();
            if let Some(answer) = controller.receive(clock.now(), &bytes[..read]) {
                let _ = socket.send_to(&answer, from);
            }
        }
    });
    at
}
