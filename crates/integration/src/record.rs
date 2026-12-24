use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_core::Alarm;
use caudalis_host::{Clock, SystemClock};
use caudalis_proto::field::{AckResult, Command, OutputValue};
use caudalis_proto::{DeviceId, FieldProcessorId, Uptime};

/// Something that happened in the installation.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A node may command until this moment. Every node uses the same clock here.
    Authority {
        node: String,
        epoch: u64,
        until: Uptime,
    },
    /// A node gave up control before it had to.
    Ended {
        node: String,
        epoch: u64,
    },
    Alarm {
        node: String,
        alarm: Alarm,
    },
    /// A field processor decided on a command.
    Decided {
        field: FieldProcessorId,
        command: Command,
        result: AckResult,
    },
    /// A sign changed.
    Showed {
        device: DeviceId,
        value: OutputValue,
    },
    Note(String),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub at: Uptime,
    pub event: Event,
}

/// Everything that happened, in order.
#[derive(Clone)]
pub struct Record {
    pub clock: Arc<dyn Clock>,
    entries: Arc<Mutex<Vec<Entry>>>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock::new().unwrap()),
            entries: Arc::default(),
        }
    }
}

/// How long a command that left in time may take, on a busy machine.
const ON_ITS_WAY: Duration = Duration::from_millis(1_000);

impl Record {
    pub fn now(&self) -> Uptime {
        self.clock.now().uptime
    }

    pub fn add(&self, event: Event) {
        let mut entries = self.entries.lock().unwrap();
        // Read within the lock, so that the times are in order.
        let at = self.now();
        entries.push(Entry { at, event });
    }

    pub fn note(&self, text: impl Into<String>) {
        self.add(Event::Note(text.into()));
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.entries.lock().unwrap().clone()
    }

    /// The longest time between two commands taking effect on a device.
    pub fn interruption(&self, device: &DeviceId, from: Uptime, to: Uptime) -> Duration {
        let entries = self.entries();
        let applied = entries.iter().filter_map(|entry| match &entry.event {
            Event::Decided {
                command,
                result: AckResult::Applied,
                ..
            } if command.device_id == device.as_str() => Some(entry.at),
            _ => None,
        });
        let within: Vec<_> = applied.filter(|at| (from..=to).contains(at)).collect();
        assert!(within.len() > 10, "too few commands: {}", within.len());
        let ends = [from].into_iter().chain(within);
        let ends: Vec<_> = ends.chain([to]).collect();
        let gaps = ends.windows(2).map(|w| w[1].since(w[0]));
        gaps.max().unwrap_or_default()
    }

    /// Checks what must hold in any run. Returns what does not.
    pub fn check(&self) -> Vec<String> {
        let mut found = Vec::new();
        let entries = self.entries();
        // INV-01, INV-02, INV-04: a tenure ends before the next begins, and epochs rise.
        let mut last: Option<(&str, u64, Uptime)> = None;
        // INV-05: the highest epoch each field processor has seen.
        let mut seen: BTreeMap<&FieldProcessorId, u64> = BTreeMap::new();
        // INV-06: the last command each device applied.
        let mut applied: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
        // INV-02: when each tenure ended.
        let mut ends: BTreeMap<u64, Uptime> = BTreeMap::new();
        for Entry { at, event } in &entries {
            match event {
                // A program that was frozen says it when it runs again.
                Event::Authority { until, .. } if until <= at => {}
                Event::Authority { node, epoch, until } => {
                    match last {
                        Some((holder, held, end)) if (holder, held) != (node, *epoch) => {
                            if *epoch <= held {
                                found.push(format!("INV-04 {at}: {node} {epoch} after {held}"));
                            }
                            if *at < end {
                                found
                                    .push(format!("INV-01 {at}: {node}, and {holder} until {end}"));
                            }
                        }
                        _ => {}
                    }
                    last = Some((node, *epoch, *until));
                    ends.insert(*epoch, *until);
                }
                Event::Ended { node, epoch } => {
                    if let Some((holder, held, end)) = &mut last
                        && (*holder, *held) == (node.as_str(), *epoch)
                    {
                        *end = *at.min(end);
                        ends.insert(*epoch, *end);
                    }
                }
                Event::Decided {
                    field,
                    command,
                    result,
                } => {
                    let this = (command.epoch(), command.sequence());
                    let highest = seen.entry(field).or_default();
                    let done = applied.get(command.device_id.as_str()).copied();
                    if *result == AckResult::Applied {
                        let end = ends.get(&this.0).map(|end| *end + ON_ITS_WAY);
                        if end.is_none_or(|end| *at > end) {
                            found.push(format!("INV-02 {at}: {this:?}, sent after its tenure"));
                        }
                        if this.0 < *highest {
                            found.push(format!("INV-05 {at}: {this:?} below {highest}"));
                        }
                        if done.is_some_and(|done| this <= done) {
                            found.push(format!("INV-06 {at}: {this:?} after {done:?}"));
                        }
                        applied.insert(&command.device_id, this);
                    }
                    *highest = this.0.max(*highest);
                }
                _ => {}
            }
        }
        found
    }

    /// The nodes that held control, in order.
    pub fn holders(&self) -> Vec<(String, u64)> {
        let mut holders: Vec<(String, u64)> = Vec::new();
        for entry in self.entries() {
            if let Event::Authority { node, epoch, .. } = entry.event
                && holders.last() != Some(&(node.clone(), epoch))
            {
                holders.push((node, epoch));
            }
        }
        holders
    }

    /// How many commands came a second time, over the other site.
    pub fn duplicates(&self) -> usize {
        let results = self.entries().into_iter().map(|entry| entry.event);
        let second = |event: &Event| {
            matches!(
                event,
                Event::Decided {
                    result: AckResult::AlreadyApplied,
                    ..
                }
            )
        };
        results.filter(second).count()
    }

    /// Who raised an alarm.
    pub fn alarms(&self) -> Vec<(String, Alarm)> {
        let alarms = self.entries().into_iter().filter_map(|e| match e.event {
            Event::Alarm { node, alarm } => Some((node, alarm)),
            _ => None,
        });
        alarms.collect()
    }

    /// The end of the record, for a failure message.
    pub fn tail(&self) -> String {
        let entries = self.entries();
        let interesting =
            |entry: &&Entry| !matches!(entry.event, Event::Showed { .. } | Event::Decided { .. });
        let mut lines = Vec::new();
        let mut authority = None;
        for entry in entries.iter().filter(interesting) {
            if let Event::Authority { node, epoch, .. } = &entry.event
                && authority.replace((node.clone(), *epoch)) == Some((node.clone(), *epoch))
            {
                continue;
            }
            lines.push(format!("{} {:?}", entry.at, entry.event));
        }
        lines.join("\n")
    }
}
