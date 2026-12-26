use std::time::Duration;

use caudalis_proto::{Now, Timestamp, Uptime};
use caudalis_rta_controller::{Controller, ControllerConfig, Model};

pub const ADDRESS: u8 = 2;
pub const BROADCAST: u8 = 0xFE;

pub const VMS: Model = Model::Vms {
    lines: 3,
    columns: 6,
};
pub const LUMS: Model = Model::Lums {
    rows: 4,
    columns: 3,
};
pub const VSS: Model = Model::Vss {
    rows: 3,
    columns: 6,
};

pub fn crc(bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0_u16;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            let carry = crc & 0x8000 != 0;
            crc <<= 1;
            if carry {
                crc ^= 0x1021;
            }
        }
    }
    crc.to_be_bytes()
}

/// A message with its message CRC.
pub fn sealed(message: &[u8]) -> Vec<u8> {
    [message, &crc(message)].concat()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn ended(packet: String) -> Vec<u8> {
    let end = hex(&crc(packet.as_bytes()));
    format!("{packet}{end}\x03").into_bytes()
}

pub fn data(sent: u8, received: u8, address: u8, message: &[u8]) -> Vec<u8> {
    let header = hex(&[sent, received, address]);
    ended(format!("\x01{header}\x02{}", hex(message)))
}

pub fn ack(received: u8) -> Vec<u8> {
    ended(format!("\x06{}", hex(&[received, ADDRESS])))
}

pub fn nak(received: u8) -> Vec<u8> {
    ended(format!("\x15{}", hex(&[received, ADDRESS])))
}

fn next(number: u8) -> u8 {
    if number == 255 { 1 } else { number + 1 }
}

/// The master of 3.4.1, as in Appendix B.
fn password(seed: u8) -> [u8; 2] {
    let mut register = u16::from(seed.wrapping_add(0x22));
    for _ in 0..16 {
        let bits = [0x20, 0x80, 0x100].map(|bit| u16::from(register & bit != 0));
        register = (register << 1) + (bits[0] ^ bits[1] ^ bits[2]);
    }
    register.wrapping_add(0x5A5A).to_be_bytes()
}

/// A master that takes nothing but exactly the right answer.
pub struct Master {
    pub controller: Controller,
    pub now: Now,
    /// N(S) and N(R) of its next packet, or none without a session.
    pub numbers: Option<(u8, u8)>,
}

impl Master {
    pub fn offline(signs: &[Model]) -> Self {
        let config = ControllerConfig {
            address: ADDRESS,
            broadcast: Some(BROADCAST),
            seed_offset: 0x22,
            password_offset: 0x5A5A,
            signs: signs.to_vec(),
            session_timeout: Duration::from_secs(120),
        };
        Self {
            controller: Controller::new(config, 7),
            now: Now {
                // 26 December 2026, 10:20:30, a Saturday.
                wall: Timestamp::from_millis(1_798_280_430_000),
                uptime: Uptime::from_millis(5_000),
            },
            numbers: None,
        }
    }

    pub fn new(signs: &[Model]) -> Self {
        let mut master = Self::offline(signs);
        master.log_in();
        master
    }

    pub fn wait(&mut self, millis: u64) {
        let time = Duration::from_millis(millis);
        self.now.wall = self.now.wall + time;
        self.now.uptime = self.now.uptime + time;
    }

    pub fn raw(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.controller.receive(self.now, bytes)
    }

    /// Sends a message and returns the reply, having checked everything around it.
    pub fn ask(&mut self, message: &[u8]) -> Vec<u8> {
        let (sent, received) = self.numbers.unwrap_or((0, 0));
        let answer = self.raw(&data(sent, received, ADDRESS, message));
        let expected = self.numbers.map_or(0, |_| next(sent));
        if self.numbers.is_some() {
            self.numbers = Some((expected, next(received)));
        }
        self.reply(&answer, received, expected)
    }

    /// Checks that an answer is an ACK and a data packet with these numbers.
    pub fn reply(&self, answer: &[u8], sent: u8, received: u8) -> Vec<u8> {
        let ack = ack(received);
        assert_eq!(&answer[..ack.len()], ack, "the ACK");
        let packet = &answer[ack.len()..];
        let text = std::str::from_utf8(packet).unwrap();
        let digits = &text[8..text.len() - 5];
        let message: Vec<_> = (0..digits.len() / 2)
            .map(|at| u8::from_str_radix(&digits[at * 2..at * 2 + 2], 16).unwrap())
            .collect();
        assert_eq!(packet, data(sent, received, ADDRESS, &message));
        message
    }

    pub fn log_in(&mut self) {
        self.numbers = None;
        let seed = self.ask(&[0x02]);
        assert_eq!((seed.len(), seed[0]), (2, 0x03));
        let [high, low] = password(seed[1]);
        assert_eq!(self.ask(&[0x04, high, low]), [0x01, 0x04]);
        self.numbers = Some((0, 0));
    }

    /// Sends a command that must be done.
    pub fn done(&mut self, message: &[u8]) {
        let reply = self.ask(message);
        match message[0] {
            0x0A..=0x0D | 0x1D | 0x2B => {
                assert_eq!(reply[..3], [0x06, 1, 0], "to {message:02X?}");
            }
            code => assert_eq!(reply, [0x01, code], "to {message:02X?}"),
        }
    }

    /// Sends a command that must be refused, and looks that the status says so too.
    #[track_caller]
    pub fn refused(&mut self, message: &[u8], error: u8) {
        let code = message.first().copied().unwrap_or(0);
        assert_eq!(self.ask(message), [0x00, code, error], "to {message:02X?}");
        assert_eq!(self.ask(&[0x05])[2], error);
    }

    /// The error code of the controller, and the nine bytes of each sign.
    pub fn status(&mut self) -> (u8, Vec<[u8; 9]>) {
        let reply = self.ask(&[0x05]);
        let (signs, rest) = reply[14..].as_chunks::<9>();
        assert_eq!((signs.len(), rest.len()), (reply[13].into(), 0));
        (reply[12], signs.to_vec())
    }

    /// Frame, message and plan of a sign, from its status.
    pub fn showing(&mut self, sign: usize) -> (u8, u8, u8) {
        let status = self.status().1[sign - 1];
        (status[3], status[5], status[7])
    }

    pub fn text(&mut self, id: u8, text: &str) {
        let count = u8::try_from(text.len()).unwrap();
        let header = [0x0A, id, id + 100, 0, 0, 0, count];
        self.done(&sealed(&[&header, text.as_bytes()].concat()));
    }

    pub fn lines(&self, sign: u8) -> Vec<String> {
        self.controller.face(sign, self.now).unwrap().lines
    }

    pub fn blank(&self, sign: u8) -> bool {
        self.controller.face(sign, self.now).unwrap().blank()
    }
}

/// A graphics frame for a sign of so many pixels.
pub fn graphics(
    id: u8,
    (rows, columns): (u8, u8),
    colour: u8,
    devices: u8,
    bits: &[u8],
) -> Vec<u8> {
    let length = u8::try_from(bits.len()).unwrap();
    let header = [0x0B, id, 1, rows, columns, colour, devices, 0, length];
    sealed(&[&header, bits].concat())
}

/// The same as a high resolution frame.
pub fn high(id: u8, (rows, columns): (u8, u8), colour: u8, devices: u8, bits: &[u8]) -> Vec<u8> {
    let length = u8::try_from(bits.len()).unwrap();
    let header = [
        0x1D, id, 1, 0, rows, 0, columns, colour, devices, 0, 0, 0, length,
    ];
    sealed(&[&header, bits].concat())
}
