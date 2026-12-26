use std::time::Duration;

use caudalis_ntcip_controller::{Colours, Controller, ControllerConfig, Face, Model};
use caudalis_proto::{Now, Timestamp, Uptime};

/// A value on the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Null,
    Number(i64),
    Text(Vec<u8>),
    /// Any other type.
    Other(u8, Vec<u8>),
}

impl From<i64> for Data {
    fn from(number: i64) -> Self {
        Self::Number(number)
    }
}

impl From<&[u8]> for Data {
    fn from(text: &[u8]) -> Self {
        Self::Text(text.to_vec())
    }
}

impl From<&str> for Data {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

/// The name of an object below the node `dms`, with its instance: `6.1.0`.
pub type Name = String;

pub fn tlv(tag: u8, contents: &[u8]) -> Vec<u8> {
    let length = contents.len();
    // Always the longest form for whatever does not fit into one octet.
    let head = if length < 128 {
        vec![tag, length as u8]
    } else {
        vec![tag, 0x82, (length / 256) as u8, (length % 256) as u8]
    };
    [head, contents.to_vec()].concat()
}

pub fn number(value: i64) -> Vec<u8> {
    let mut octets = value.to_be_bytes().to_vec();
    while octets.len() > 1
        && ((octets[0] == 0 && octets[1] < 128) || (octets[0] == 255 && octets[1] >= 128))
    {
        octets.remove(0);
    }
    octets
}

fn encode(data: &Data) -> Vec<u8> {
    match data {
        Data::Null => tlv(5, &[]),
        Data::Number(value) => tlv(2, &number(*value)),
        Data::Text(text) => tlv(4, text),
        Data::Other(tag, contents) => tlv(*tag, contents),
    }
}

const DMS: [u8; 10] = [0x2B, 6, 1, 4, 1, 0x89, 0x36, 4, 2, 3];

fn name(text: &str) -> Vec<u8> {
    let mut contents = DMS.to_vec();
    for part in text.split('.').filter(|part| !part.is_empty()) {
        let part: u32 = part.parse().unwrap();
        for shift in [28, 21, 14, 7] {
            if part >> shift > 0 {
                contents.push((part >> shift) as u8 | 128);
            }
        }
        contents.push(part as u8 & 127);
    }
    contents
}

pub fn message(community: &str, pdu: u8, id: i64, bindings: &[(Name, Data)]) -> Vec<u8> {
    let list: Vec<u8> = bindings
        .iter()
        .flat_map(|(object, data)| tlv(0x30, &[tlv(6, &name(object)), encode(data)].concat()))
        .collect();
    let zero = tlv(2, &[0]);
    let pdu = tlv(
        pdu,
        &[
            tlv(2, &number(id)),
            zero.clone(),
            zero.clone(),
            tlv(0x30, &list),
        ]
        .concat(),
    );
    tlv(0x30, &[zero, tlv(4, community.as_bytes()), pdu].concat())
}

fn take<'a>(bytes: &mut &'a [u8]) -> (u8, &'a [u8]) {
    let (length, start) = match bytes[1] {
        short @ 0..=127 => (usize::from(short), 2),
        0x81 => (usize::from(bytes[2]), 3),
        0x82 => (usize::from(bytes[2]) * 256 + usize::from(bytes[3]), 4),
        other => panic!("a length that begins with {other}"),
    };
    let found = (bytes[0], &bytes[start..start + length]);
    *bytes = &bytes[start + length..];
    found
}

fn integer(contents: &[u8]) -> i64 {
    assert_eq!(number(value_of(contents)), contents, "not minimal");
    value_of(contents)
}

fn value_of(contents: &[u8]) -> i64 {
    let first = i64::from(contents[0] as i8);
    contents[1..]
        .iter()
        .fold(first, |value, octet| value * 256 + i64::from(*octet))
}

fn text_of(contents: &[u8]) -> Name {
    let rest = contents.strip_prefix(&DMS[..]).unwrap();
    let mut parts = Vec::new();
    let mut part = 0_u32;
    for octet in rest {
        part = part * 128 + u32::from(octet & 127);
        if octet & 128 == 0 {
            parts.push(part.to_string());
            part = 0;
        }
    }
    parts.join(".")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub id: i64,
    pub status: i64,
    pub index: i64,
    pub bindings: Vec<(Name, Data)>,
}

pub fn reply(mut bytes: &[u8]) -> Reply {
    assert!(bytes.len() <= 1472);
    let (tag, mut message) = take(&mut bytes);
    assert_eq!((tag, bytes.len()), (0x30, 0));
    assert_eq!(take(&mut message), (2, &[0][..]));
    assert_eq!(take(&mut message).0, 4);
    let (tag, mut pdu) = take(&mut message);
    assert_eq!((tag, message.len()), (0xA2, 0));
    let mut field = || {
        let (tag, contents) = take(&mut pdu);
        assert_eq!(tag, 2);
        integer(contents)
    };
    let (id, status, index) = (field(), field(), field());
    let (_, mut list) = take(&mut pdu);
    assert!(pdu.is_empty());
    let mut bindings = Vec::new();
    while !list.is_empty() {
        let (_, mut binding) = take(&mut list);
        let (_, object) = take(&mut binding);
        let (tag, contents) = take(&mut binding);
        assert!(binding.is_empty());
        let data = match tag {
            2 => Data::Number(integer(contents)),
            4 => Data::Text(contents.to_vec()),
            5 => Data::Null,
            _ => Data::Other(tag, contents.to_vec()),
        };
        bindings.push((text_of(object), data));
    }
    Reply {
        id,
        status,
        index,
        bindings,
    }
}

/// The checksum of 4.2.1, bit by bit from the other end than the controller has it.
pub fn crc(bytes: &[u8]) -> u16 {
    let mut register = 0xFFFF_u32;
    for byte in bytes {
        for bit in 0..8 {
            let one = u32::from(byte >> bit & 1) ^ (register >> 15 & 1);
            register = (register << 1 & 0xFFFF) ^ (one * 0x1021);
        }
    }
    // The first bit on the line is the highest of the register, and an octet begins with its
    // lowest.
    let sent = !(register as u16);
    u16::from_be_bytes([(sent >> 8) as u8, sent as u8].map(u8::reverse_bits))
}

pub fn message_crc(multi: &str) -> u16 {
    crc(&[multi.as_bytes(), &[0, 0]].concat())
}

pub const GEN_ERR: i64 = 5;
pub const BAD_VALUE: i64 = 3;
pub const NO_SUCH_NAME: i64 = 2;
pub const TOO_BIG: i64 = 1;

/// A controller with a station that asks it.
pub struct Station {
    pub controller: Controller,
    pub millis: u64,
}

pub const VMS: Model = Model::Vms {
    lines: 3,
    columns: 18,
};
pub const LUMS: Model = Model::Lums {
    rows: 48,
    columns: 48,
};

pub fn config(model: Model, colours: Colours) -> ControllerConfig {
    ControllerConfig {
        model,
        colours,
        community: "public".into(),
        volatile_messages: 4,
        changeable_messages: 3,
        graphics: 5,
        graphic_block: 500,
        busy: Duration::ZERO,
    }
}

impl Station {
    pub fn new(model: Model, colours: Colours) -> Self {
        Self::with(config(model, colours))
    }

    pub fn with(config: ControllerConfig) -> Self {
        Self {
            controller: Controller::new(config, 1),
            millis: 1_000,
        }
    }

    pub fn now(&self) -> Now {
        Now {
            wall: Timestamp::from_millis(1_800_000_000_000 + self.millis),
            uptime: Uptime::from_millis(self.millis),
        }
    }

    pub fn wait(&mut self, seconds: u64) {
        self.millis += seconds * 1_000;
    }

    pub fn send(&mut self, pdu: u8, bindings: &[(Name, Data)]) -> Reply {
        let sent = message("public", pdu, 77, bindings);
        let reply = reply(&self.controller.receive(self.now(), &sent).unwrap());
        assert_eq!(reply.id, 77);
        reply
    }

    pub fn try_get(&mut self, objects: &[&str]) -> Reply {
        let bindings: Vec<_> = objects.iter().map(|o| ((*o).into(), Data::Null)).collect();
        self.send(0xA0, &bindings)
    }

    pub fn get(&mut self, object: &str) -> Data {
        let mut reply = self.try_get(&[object]);
        assert_eq!(reply.status, 0, "GET {object}");
        reply.bindings.remove(0).1
    }

    pub fn number(&mut self, object: &str) -> i64 {
        match self.get(object) {
            Data::Number(value) => value,
            other => panic!("{object} is {other:?}"),
        }
    }

    pub fn text(&mut self, object: &str) -> Vec<u8> {
        match self.get(object) {
            Data::Text(text) => text,
            other => panic!("{object} is {other:?}"),
        }
    }

    /// Returns error-status and error-index.
    pub fn set(&mut self, bindings: &[(&str, Data)]) -> (i64, i64) {
        let bindings: Vec<_> = bindings
            .iter()
            .map(|(object, data)| ((*object).to_owned(), data.clone()))
            .collect();
        let reply = self.send(0xA3, &bindings);
        assert_eq!(reply.bindings, bindings, "a SET is repeated");
        (reply.status, reply.index)
    }

    pub fn set_one(&mut self, object: &str, data: impl Into<Data>) -> i64 {
        let (status, index) = self.set(&[(object, data.into())]);
        assert_eq!(index, i64::from(status != 0));
        status
    }

    /// Defines a message in changeable (3) or volatile (4) memory, and returns its state.
    pub fn define(&mut self, kind: u8, row: u16, multi: &str, priority: i64) -> i64 {
        let cell = |column: u8| format!("5.8.1.{column}.{kind}.{row}");
        assert_eq!(self.set_one(&cell(9), 6), 0);
        let data = [(&*cell(3), multi.into()), (&*cell(8), priority.into())];
        assert_eq!(self.set(&data), (0, 0));
        assert_eq!(self.set_one(&cell(9), 7), 0);
        self.number(&cell(9))
    }

    /// Defines and activates a message in volatile row 1.
    pub fn show(&mut self, multi: &str) -> i64 {
        assert_eq!(
            self.define(4, 1, multi, 1),
            4,
            "{multi}: {:?}",
            self.syntax()
        );
        self.activate(65_535, 255, (4, 1), message_crc(multi))
    }

    pub fn activate(&mut self, minutes: u16, priority: u8, place: (u8, u16), crc: u16) -> i64 {
        self.set_one("6.3.0", &code(minutes, priority, place, crc)[..])
    }

    /// dmsMultiSyntaxError and its position.
    pub fn syntax(&mut self) -> (i64, i64) {
        (self.number("6.18.0"), self.number("6.19.0"))
    }

    pub fn face(&self) -> Face {
        self.controller.face(self.now())
    }

    pub fn lines(&self) -> Vec<String> {
        self.face().lines
    }
}

pub fn id((kind, row): (u8, u16), crc: u16) -> [u8; 5] {
    let ([a, b], [c, d]) = (row.to_be_bytes(), crc.to_be_bytes());
    [kind, a, b, c, d]
}

pub fn code(minutes: u16, priority: u8, place: (u8, u16), crc: u16) -> [u8; 12] {
    let [a, b] = minutes.to_be_bytes();
    let [c, d, e, f, g] = id(place, crc);
    [a, b, priority, c, d, e, f, g, 10, 1, 2, 3]
}
