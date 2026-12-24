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
mod ids;
mod time;

pub use bytes::Bytes;
pub use check::{CommandHeader, Instruction, MissingField};
pub use ids::{CorridorId, DeviceId, FieldProcessorId, IncidentId, NodeId, PlanId, SiteId};
pub use prost::{DecodeError, Message};
pub use time::{Now, Timestamp, Uptime};

/// The field protocol, version 1.
#[allow(missing_docs, clippy::all)]
pub mod field {
    include!(concat!(env!("OUT_DIR"), "/caudalis.field.v1.rs"));
}
