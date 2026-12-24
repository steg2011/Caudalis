use std::fmt;

use caudalis_core::{CommandId, CommandStatus};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, LaneState, OutputValue};
use caudalis_proto::{DeviceId, Timestamp};

use crate::Endpoint;

/// Something that happened in a run.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The core sent a command.
    Issued {
        /// The node that sent it.
        node: Endpoint,
        /// The command.
        id: CommandId,
        /// What the device should show.
        value: OutputValue,
    },
    /// The lease store started a new tenure.
    Granted {
        /// The new holder.
        node: Endpoint,
        /// The tenure's epoch.
        epoch: u64,
    },
    /// A node learned that it holds the lease until a certain moment.
    Authority {
        /// The node.
        node: Endpoint,
        /// The epoch it may command under.
        epoch: u64,
        /// Its fence, converted from its own clock to true time.
        until: Timestamp,
    },
    /// A field processor decided on a copy of a command.
    Decided {
        /// The field processor.
        field: Endpoint,
        /// Its own clock at that moment.
        clock: Timestamp,
        /// The command.
        id: CommandId,
        /// The command's expiry.
        expires_at: Timestamp,
        /// What the device should show.
        value: OutputValue,
        /// The decision.
        result: AckResult,
    },
    /// A sign changed what it shows.
    Showed {
        /// The field processor driving it.
        field: Endpoint,
        /// The sign.
        device: DeviceId,
        /// What it shows now.
        value: OutputValue,
    },
    /// A field processor's agent stopped.
    Stopped {
        /// The field processor.
        field: Endpoint,
        /// The device whose command it had accepted but not yet shown, if any.
        during: Option<DeviceId>,
    },
    /// A field processor's agent is about to start.
    Starting {
        /// The field processor.
        field: Endpoint,
    },
    /// A field processor's agent could not start.
    StartFailed {
        /// The field processor.
        field: Endpoint,
        /// Why.
        reason: String,
    },
    /// What the core believed about a command at the end.
    Settled {
        /// The command.
        id: CommandId,
        /// The core's view of it.
        status: CommandStatus,
    },
    /// A fault or other step made by the scenario, for people reading the trace.
    Note(String),
}

/// An event and the true time at which it happened.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// True time, which no node can see.
    pub at: Timestamp,
    /// What happened.
    pub event: Event,
}

/// Everything that happened in a run, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// When the run began.
    pub start: Timestamp,
    /// The events.
    pub entries: Vec<Entry>,
}

impl History {
    /// Adds an event.
    pub fn record(&mut self, at: Timestamp, event: Event) {
        self.entries.push(Entry { at, event });
    }
}

struct Shown<'a>(&'a OutputValue);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.value {
            None => f.write_str("nothing"),
            Some(Value::SpeedKmh(kmh)) => write!(f, "{kmh} km/h"),
            Some(Value::Lane(lane)) => match LaneState::try_from(*lane) {
                Ok(lane) => write!(f, "{lane:?}"),
                Err(_) => write!(f, "lane state {lane}"),
            },
            Some(Value::Text(text)) => write!(f, "{text:?}"),
        }
    }
}

struct Id<'a>(&'a CommandId);

impl fmt::Display for Id<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}.{}", self.0.device, self.0.epoch, self.0.sequence)
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Issued { node, id, value } => {
                write!(f, "{node} issued {} = {}", Id(id), Shown(value))
            }
            Self::Granted { node, epoch } => write!(f, "etcd gave {node} the lease, epoch {epoch}"),
            Self::Authority { node, epoch, until } => {
                write!(f, "{node} may command until {until}, epoch {epoch}")
            }
            Self::Decided {
                field,
                clock,
                id,
                expires_at,
                value,
                result,
            } => write!(
                f,
                "{field} decided {} = {}: {result:?} (clock {clock}, expiry {expires_at})",
                Id(id),
                Shown(value),
            ),
            Self::Showed {
                field,
                device,
                value,
            } => {
                write!(f, "{field} {device} shows {}", Shown(value))
            }
            Self::Stopped {
                field,
                during: None,
            } => write!(f, "{field} stopped"),
            Self::Stopped {
                field,
                during: Some(device),
            } => {
                write!(f, "{field} crashed before it could change {device}")
            }
            Self::Starting { field } => write!(f, "{field} starts"),
            Self::StartFailed { field, reason } => write!(f, "{field} did not start: {reason}"),
            Self::Settled { id, status } => write!(f, "core: {} is {status:?}", Id(id)),
            Self::Note(text) => f.write_str(text),
        }
    }
}

impl fmt::Display for History {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for entry in &self.entries {
            let elapsed = entry.at.since(self.start);
            writeln!(f, "{:>10.3}s  {}", elapsed.as_secs_f64(), entry.event)?;
        }
        Ok(())
    }
}
