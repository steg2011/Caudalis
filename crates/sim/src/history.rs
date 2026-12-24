use std::collections::BTreeSet;
use std::fmt;

use caudalis_control::RoadModel;
use caudalis_core::{Alarm, CommandId, CommandStatus};
use caudalis_fp_agent::{AgentConfig, AgentEvent};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, Command, CommandAction, LaneState, OutputValue};
use caudalis_proto::{DeviceId, PlanId, SiteId, Timestamp};

use crate::Endpoint;

/// Something that happened in a run.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The core sent a command.
    Issued {
        /// The node that sent it.
        node: Endpoint,
        /// The command.
        command: Command,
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
        command: Command,
        /// The decision.
        result: AckResult,
        /// It was refused, but a restart will try it again.
        in_doubt: bool,
    },
    /// Which devices a field processor has, and its settings. Comes before anything it does.
    Configured(AgentConfig),
    /// Somebody at the cabinet set or emptied the local maintenance slot.
    Maintenance {
        /// The device.
        device: DeviceId,
        /// What it should show. `None` empties the slot.
        value: Option<OutputValue>,
    },
    /// A field processor's session with a site opened or closed.
    Session {
        /// The field processor.
        field: Endpoint,
        /// The site.
        site: SiteId,
        /// True if it opened.
        up: bool,
    },
    /// A field processor gave up on the centre (INV-16).
    GaveUp {
        /// The field processor.
        field: Endpoint,
        /// What it gave up.
        what: AgentEvent,
    },
    /// A field processor's disk fell behind what it has in memory, or caught up.
    Unsaved {
        /// The field processor.
        field: Endpoint,
        /// True if the disk is behind.
        unsaved: bool,
    },
    /// An operator confirmed a plan. Its commands follow at the same moment.
    Confirmed {
        /// The node.
        node: Endpoint,
        /// The plan.
        plan: PlanId,
    },
    /// An operator cleared a plan. Its commands follow at the same moment.
    Cleared {
        /// The node.
        node: Endpoint,
        /// The plan.
        plan: PlanId,
    },
    /// A node raised an alarm.
    Alarm {
        /// The node.
        node: Endpoint,
        /// The alarm.
        alarm: Alarm,
    },
    /// The road that every node knows from now on.
    Road(RoadModel),
    /// A sign went dark, or works again.
    Dark {
        /// The sign.
        device: DeviceId,
        /// True if it is dark.
        dark: bool,
    },
    /// A sign controller refused a value.
    Refused {
        /// The sign.
        device: DeviceId,
        /// What it refused.
        value: OutputValue,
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
        /// It crashed between saving something and showing it.
        crashed: bool,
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
    /// What a node knew about a device at the end, from the reports it had.
    Known {
        /// The node.
        node: Endpoint,
        /// The device.
        device: DeviceId,
        /// What it was reported to show.
        value: Option<OutputValue>,
        /// The plans it was reported to follow.
        plans: BTreeSet<PlanId>,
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

struct Order<'a>(&'a Command);

impl fmt::Display for Order<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let command = self.0;
        write!(
            f,
            "{} {:?}",
            Id(&CommandId::of(command)),
            command.source_class()
        )?;
        if let Some(plan) = &command.plan {
            write!(f, " {}", plan.plan_id)?;
        }
        match &command.value {
            Some(value) if command.action() != CommandAction::Release => {
                write!(f, " = {}", Shown(value))
            }
            _ => f.write_str(" released"),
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
            Self::Issued { node, command } => write!(f, "{node} issued {}", Order(command)),
            Self::Granted { node, epoch } => write!(f, "etcd gave {node} the lease, epoch {epoch}"),
            Self::Authority { node, epoch, until } => {
                write!(f, "{node} may command until {until}, epoch {epoch}")
            }
            Self::Decided {
                field,
                clock,
                command,
                result,
                in_doubt,
            } => write!(
                f,
                "{field} decided {}: {result:?}{} (clock {clock}, expiry {})",
                Order(command),
                if *in_doubt { ", in doubt" } else { "" },
                Timestamp::from_millis(command.expires_at_ms()),
            ),
            Self::Configured(config) => {
                write!(f, "{} has {} devices", config.id, config.devices.len())
            }
            Self::Maintenance {
                device,
                value: Some(value),
            } => write!(f, "{device} set at the cabinet to {}", Shown(value)),
            Self::Maintenance {
                device,
                value: None,
            } => write!(f, "{device} given back at the cabinet"),
            Self::Session { field, site, up } => {
                let what = if *up {
                    "connected to"
                } else {
                    "disconnected from"
                };
                write!(f, "{field} {what} site {site}")
            }
            Self::GaveUp { field, what } => write!(f, "{field} is alone: {what:?}"),
            Self::Unsaved { field, unsaved } => {
                let what = if *unsaved { "is behind" } else { "caught up" };
                write!(f, "{field} disk {what}")
            }
            Self::Confirmed { node, plan } => write!(f, "{node} confirmed plan {plan}"),
            Self::Cleared { node, plan } => write!(f, "{node} cleared plan {plan}"),
            Self::Alarm { node, alarm } => write!(f, "{node} alarm: {alarm:?}"),
            Self::Road(road) => write!(f, "road model {}", road.version),
            Self::Dark { device, dark: true } => write!(f, "{device} goes dark"),
            Self::Dark { device, .. } => write!(f, "{device} works again"),
            Self::Refused { device, value } => write!(f, "{device} refuses {}", Shown(value)),
            Self::Known {
                node,
                device,
                value,
                ..
            } => match value {
                Some(value) => write!(f, "{node} knows {device} shows {}", Shown(value)),
                None => write!(f, "{node} knows nothing of {device}"),
            },
            Self::Showed {
                field,
                device,
                value,
            } => {
                write!(f, "{field} {device} shows {}", Shown(value))
            }
            Self::Stopped {
                field,
                crashed: false,
            } => write!(f, "{field} stopped"),
            Self::Stopped {
                field,
                crashed: true,
            } => write!(f, "{field} crashed before it could change a sign"),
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
