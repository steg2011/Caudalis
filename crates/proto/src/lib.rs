//! Message contracts shared by every Caudalis service.
//!
//! What belongs here: the protobuf definitions for the field protocol and the operator
//! event log, the generated Rust types, and checks on message shape that every receiver
//! needs. A message that crosses a process boundary is defined here and nowhere else.
//!
//! What does not: behaviour. How a command is sequenced, accepted or displayed belongs to
//! `core`, `fp-agent` and the drivers. Changes must stay backward compatible with the
//! previous release (ADR 0011).

mod check;
mod event;
mod hash;
mod ids;
mod time;

pub use bytes::Bytes;
pub use check::{CommandHeader, Instruction, MissingField};
pub use event::{BadEvent, EventId};
pub use hash::{FNV_OFFSET, checksum, fnv};
pub use ids::{CorridorId, DeviceId, FieldProcessorId, IncidentId, NodeId, PlanId, SiteId};
pub use prost::{DecodeError, Message};
pub use time::{Now, ROUND_MS, Timestamp, Uptime, round_of};

/// The field protocol, version 1.
#[allow(missing_docs, clippy::all)]
pub mod field {
    include!(concat!(env!("OUT_DIR"), "/caudalis.field.v1.rs"));
}

/// The operator event log, version 1.
#[allow(missing_docs, clippy::all)]
pub mod log {
    include!(concat!(env!("OUT_DIR"), "/caudalis.log.v1.rs"));
}

/// What the control algorithms remember and work out, version 1.
#[allow(missing_docs, clippy::all)]
pub mod control {
    include!(concat!(env!("OUT_DIR"), "/caudalis.control.v1.rs"));
}

/// What is kept in the lease store, version 1.
#[allow(missing_docs, clippy::all)]
pub mod lease {
    include!(concat!(env!("OUT_DIR"), "/caudalis.lease.v1.rs"));
}

/// The contract for plugins, version 1.
#[allow(missing_docs, clippy::all)]
pub mod plugin {
    include!(concat!(env!("OUT_DIR"), "/caudalis.plugin.v1.rs"));
}

/// Between a field processor and somebody at its cabinet, version 1.
#[allow(missing_docs, clippy::all)]
pub mod cabinet {
    include!(concat!(env!("OUT_DIR"), "/caudalis.cabinet.v1.rs"));
}

/// Between a site and the manager of a field processor, version 1.
#[allow(missing_docs, clippy::all)]
pub mod manage {
    include!(concat!(env!("OUT_DIR"), "/caudalis.manage.v1.rs"));
}

/// Who drives a device that several field processors could drive, version 1.
#[allow(missing_docs, clippy::all)]
pub mod share {
    include!(concat!(env!("OUT_DIR"), "/caudalis.share.v1.rs"));
}

/// What signs are, and whether they answer, version 1.
#[allow(missing_docs, clippy::all)]
pub mod sign {
    include!(concat!(env!("OUT_DIR"), "/caudalis.sign.v1.rs"));
}

/// What operators have to know, version 1.
#[allow(missing_docs, clippy::all)]
pub mod alarm {
    include!(concat!(env!("OUT_DIR"), "/caudalis.alarm.v1.rs"));
}

/// The operator API, version 1.
#[allow(missing_docs, clippy::all)]
pub mod api {
    include!(concat!(env!("OUT_DIR"), "/caudalis.api.v1.rs"));
}

/// What the demonstration can break, version 1.
#[allow(missing_docs, clippy::all)]
pub mod demo {
    include!(concat!(env!("OUT_DIR"), "/caudalis.demo.v1.rs"));
}

/// Encoded descriptors of the present schema.
pub const SCHEMA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/current.bin"));

/// Encoded descriptors of the previous release's schema (`frozen/README.md`).
pub const FROZEN_SCHEMA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/frozen.bin"));
