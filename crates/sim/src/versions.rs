//! Plays machines of another release by changing what they send and receive (INV-29).
//!
//! There are no binaries of another release yet. See spec 004, A16.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use caudalis_proto::{FROZEN_SCHEMA, Message, SCHEMA};
use prost_types::field_descriptor_proto::Type;
use prost_types::{DescriptorProto, FileDescriptorSet};

use crate::Endpoint;

/// The release that a machine runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Release {
    /// The one before. It has only the fields of the frozen schema.
    Previous,
    /// This one.
    #[default]
    Current,
    /// The one after. It sends fields that nobody else knows.
    Next,
}

/// Which machines run another release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mix {
    /// Both nodes of a site, as while one site has been upgraded.
    Site(char, Release),
    /// Every field processor.
    Fields(Release),
}

impl Mix {
    /// Every mix that must work.
    pub const ALL: [Self; 6] = [
        Self::Site('a', Release::Previous),
        Self::Site('b', Release::Previous),
        Self::Fields(Release::Previous),
        Self::Site('a', Release::Next),
        Self::Site('b', Release::Next),
        Self::Fields(Release::Next),
    ];

    /// The release of a machine.
    pub fn release_of(self, machine: &Endpoint) -> Release {
        let name = machine.as_str();
        match self {
            Self::Site(site, release) if name.starts_with(site) => release,
            Self::Fields(release) if name.starts_with("fp") => release,
            _ => Release::Current,
        }
    }
}

/// For each message, its fields. A field that is a message comes with the name of that.
pub(crate) struct Schema(BTreeMap<String, BTreeMap<u32, Option<String>>>);

static CURRENT: LazyLock<Schema> = LazyLock::new(|| Schema::read(SCHEMA));
static FROZEN: LazyLock<Schema> = LazyLock::new(|| Schema::read(FROZEN_SCHEMA));

/// A field number that no release will use.
const STRANGE: u32 = 18_000;

/// What arrives of a message from one machine to another.
pub(crate) fn translate(name: &str, bytes: &[u8], from: Release, to: Release) -> Vec<u8> {
    let sent = match from {
        Release::Previous => FROZEN.rewrite(name, bytes, false),
        Release::Current => bytes.to_vec(),
        Release::Next => CURRENT.rewrite(name, bytes, true),
    };
    match to {
        Release::Previous => FROZEN.rewrite(name, &sent, false),
        _ => sent,
    }
}

impl Schema {
    fn read(descriptors: &[u8]) -> Self {
        let mut messages = BTreeMap::new();
        let set = FileDescriptorSet::decode(descriptors).unwrap_or_default();
        for file in &set.file {
            for message in &file.message_type {
                add_message(&mut messages, &format!(".{}", file.package()), message);
            }
        }
        Self(messages)
    }

    /// Copies a message, keeping only the fields in this schema. With `strange`, adds fields
    /// that are in no schema to it and to every message in it.
    pub(crate) fn rewrite(&self, name: &str, mut bytes: &[u8], strange: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let fields = self.0.get(name);
        while !bytes.is_empty() {
            let field = bytes;
            let Some(key) = varint(&mut bytes) else {
                return field.to_vec();
            };
            let body = match key & 7 {
                0 => varint(&mut bytes).map(|_| None),
                1 => take(&mut bytes, 8).map(|_| None),
                2 => varint(&mut bytes)
                    .and_then(|len| take(&mut bytes, len as usize))
                    .map(Some),
                5 => take(&mut bytes, 4).map(|_| None),
                _ => None,
            };
            // Ours are always well formed. Pass anything else on as it is.
            let Some(body) = body else {
                out.extend(field);
                return out;
            };
            let Some(kind) = fields.and_then(|f| f.get(&((key >> 3) as u32))) else {
                continue;
            };
            match (kind, body) {
                (Some(message), Some(body)) => {
                    let body = self.rewrite(message, body, strange);
                    put_varint(&mut out, key);
                    put_varint(&mut out, body.len() as u64);
                    out.extend(body);
                }
                _ => out.extend(&field[..field.len() - bytes.len()]),
            }
        }
        if strange {
            put_varint(&mut out, u64::from(STRANGE) << 3);
            put_varint(&mut out, 7);
            put_varint(&mut out, u64::from(STRANGE + 1) << 3 | 2);
            put_varint(&mut out, 4);
            out.extend(b"new!");
        }
        out
    }

    /// Fields of this schema that another lacks, as `message = number`.
    pub(crate) fn lacking_in(&self, other: &Self) -> BTreeSet<String> {
        let mut lacking = BTreeSet::new();
        for (name, fields) in &self.0 {
            let others = other.0.get(name);
            let missing = fields
                .keys()
                .filter(|n| others.is_none_or(|o| !o.contains_key(n)));
            lacking.extend(missing.map(|number| format!("{name} = {number}")));
        }
        lacking
    }
}

/// The fields that the previous release does not know. If there are none, playing it proves
/// nothing.
pub fn new_fields() -> BTreeSet<String> {
    CURRENT.lacking_in(&FROZEN)
}

fn add_message(
    messages: &mut BTreeMap<String, BTreeMap<u32, Option<String>>>,
    parent: &str,
    message: &DescriptorProto,
) {
    let name = format!("{parent}.{}", message.name());
    let fields = message.field.iter().map(|field| {
        let nested = field.r#type() == Type::Message;
        let kind = nested.then(|| field.type_name().to_owned());
        (field.number() as u32, kind)
    });
    messages.insert(name.clone(), fields.collect());
    for nested in &message.nested_type {
        add_message(messages, &name, nested);
    }
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (body, rest) = bytes.split_at_checked(len)?;
    *bytes = rest;
    Some(body)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use caudalis_proto::field::output_value::Value;
    use caudalis_proto::field::{DeviceReport, Refusal, StateReport};
    use caudalis_proto::log::peer_message::Body;
    use caudalis_proto::log::{LogRecord, PeerMessage, Records};

    const REPORT: &str = ".caudalis.field.v1.StateReport";
    const PEER: &str = ".caudalis.log.v1.PeerMessage";

    fn report() -> StateReport {
        StateReport {
            field_processor_id: "fp1".into(),
            revision: 300,
            serial: 5,
            devices: vec![DeviceReport {
                device_id: "s1".into(),
                output: Some(Value::SpeedKmh(60).into()),
                refusal: Some(Refusal::default()),
                ..DeviceReport::default()
            }],
            ..StateReport::default()
        }
    }

    #[test]
    fn inv_29_the_previous_release_sees_only_its_own_fields() {
        let new = new_fields();
        assert!(
            new.contains(".caudalis.field.v1.StateReport = 5"),
            "{new:?}"
        );
        let mut expected = report();
        expected.serial = 0;
        expected.devices[0].refusal = None;
        let sent = report().encode_to_vec();
        for (from, to) in [
            (Release::Previous, Release::Current),
            (Release::Current, Release::Previous),
            (Release::Next, Release::Previous),
        ] {
            let arrived = translate(REPORT, &sent, from, to);
            assert_eq!(arrived, expected.encode_to_vec());
        }
        let same = translate(REPORT, &sent, Release::Current, Release::Current);
        assert_eq!(same, sent);
    }

    #[test]
    fn inv_29_the_next_release_adds_fields_that_change_nothing() {
        let sent = report().encode_to_vec();
        let arrived = translate(REPORT, &sent, Release::Next, Release::Current);
        // Two in the report, and in the device, its output and its refusal.
        let marks = arrived.windows(4).filter(|w| w == b"new!").count();
        assert_eq!(marks, 4);
        assert_eq!(StateReport::decode(&arrived[..]).unwrap(), report());
    }

    /// An event is compared byte for byte, so nobody may touch it on the way.
    #[test]
    fn inv_23_29_events_are_passed_on_as_they_are() {
        let record = LogRecord {
            id: None,
            event: vec![0xff, 0x07, 0x99].into(),
        };
        let message = PeerMessage {
            node_id: "a1".into(),
            body: Some(Body::Records(Records {
                records: vec![record],
            })),
        };
        let sent = message.encode_to_vec();
        for from in [Release::Previous, Release::Next] {
            let arrived = translate(PEER, &sent, from, Release::Previous);
            assert_eq!(PeerMessage::decode(&arrived[..]).unwrap(), message);
        }
    }
}
