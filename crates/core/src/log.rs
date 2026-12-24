use std::collections::BTreeMap;
use std::fmt;

use caudalis_proto::log::{self, LogRecord};
use caudalis_proto::{EventId, Message};
use tracing::error;

/// How much log goes into one message. NATS refuses messages above 1 MB.
pub(crate) const MESSAGE_BYTES: usize = 512 * 1024;

/// The largest event. There is room for one in every message.
pub(crate) const EVENT_BYTES: usize = MESSAGE_BYTES / 2;

/// The log could not be saved or read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("event log storage failed: {0}")]
pub struct LogStoreError(pub String);

/// What a node had saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredLog {
    /// The events, in any order.
    pub records: Vec<LogRecord>,
    /// How often each event was tried, for those never processed to the end.
    pub tries: BTreeMap<EventId, u32>,
}

/// Where a node keeps its copy of the event log. An event is on disk when a call returns. The
/// notes about it must outlive the process, but need not outlive a power failure.
pub trait LogStore {
    /// Reads all of it.
    fn load(&self) -> Result<StoredLog, LogStoreError>;
    /// Adds events, all or none.
    fn append(&self, records: &[LogRecord]) -> Result<(), LogStoreError>;
    /// Notes that an event is about to be tried for the given time (INV-25).
    fn trying(&self, event: EventId, attempt: u32) -> Result<(), LogStoreError>;
    /// Notes that an event was processed to the end.
    fn processed(&self, event: EventId) -> Result<(), LogStoreError>;
}

/// How far a log goes: the last event of each epoch. An epoch has no gaps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extent(BTreeMap<u64, u64>);

impl Extent {
    /// The last event of an epoch, or zero.
    pub fn last(&self, epoch: u64) -> u64 {
        self.0.get(&epoch).copied().unwrap_or_default()
    }

    /// The last epoch in which there was an event, or zero.
    pub fn newest(&self) -> u64 {
        self.0.keys().next_back().copied().unwrap_or_default()
    }

    /// Does this log have every event that the other has?
    pub fn covers(&self, other: &Self) -> bool {
        let mut epochs = other.0.iter();
        epochs.all(|(epoch, last)| self.last(*epoch) >= *last)
    }

    /// How many events that is.
    pub fn count(&self) -> u64 {
        self.0.values().sum()
    }

    /// As it is sent.
    pub fn to_proto(&self) -> Vec<log::EventId> {
        let last = self.0.iter();
        last.map(|(&epoch, &index)| log::EventId { epoch, index })
            .collect()
    }
}

impl From<BTreeMap<u64, u64>> for Extent {
    fn from(last: BTreeMap<u64, u64>) -> Self {
        Self(last)
    }
}

impl From<&[log::EventId]> for Extent {
    fn from(last: &[log::EventId]) -> Self {
        Self(last.iter().map(|id| (id.epoch, id.index)).collect())
    }
}

impl fmt::Display for Extent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let last = self
            .0
            .iter()
            .map(|(epoch, index)| format!("{epoch}.{index}"));
        write!(f, "[{}]", last.collect::<Vec<_>>().join(" "))
    }
}

/// One node's copy of the event log. Events are only ever added (ADR 0008).
#[derive(Clone, Debug)]
pub(crate) struct EventLog<S> {
    store: S,
    records: BTreeMap<EventId, LogRecord>,
    extent: Extent,
    /// This node's own events that are not on disk yet (spec 004, A7).
    unsaved: Vec<EventId>,
    /// The last attempt to write anything failed.
    failing: bool,
}

impl<S: LogStore> EventLog<S> {
    /// Reads the log from disk. Returns with it how often each unfinished event was tried.
    pub(crate) fn load(store: S) -> Result<(Self, BTreeMap<EventId, u32>), LogStoreError> {
        let stored = store.load()?;
        let mut log = Self {
            store,
            records: BTreeMap::new(),
            extent: Extent::default(),
            unsaved: Vec::new(),
            failing: false,
        };
        let mut records = stored.records;
        records.sort_by_key(LogRecord::event_id);
        for record in records {
            // An event after a gap is fetched again with the missing ones.
            if log.is_next(record.event_id()) {
                log.insert(record);
            }
        }
        Ok((log, stored.tries))
    }

    /// Did the last attempt to write to the disk fail?
    pub(crate) fn failing(&self) -> bool {
        self.failing
    }

    /// Notes that an event is about to be tried. Returns false if that cannot be saved.
    pub(crate) fn trying(&mut self, id: EventId, attempt: u32) -> bool {
        let saved = self.store.trying(id, attempt);
        self.wrote(id, saved)
    }

    /// Notes that an event was processed. If that is not saved, it is processed again after
    /// a restart.
    pub(crate) fn processed(&mut self, id: EventId) {
        let saved = self.store.processed(id);
        self.wrote(id, saved);
    }

    fn wrote(&mut self, id: EventId, saved: Result<(), LogStoreError>) -> bool {
        self.failing = saved.is_err();
        if let Err(error) = &saved {
            error!(%error, event = %id, "event log not written");
        }
        saved.is_ok()
    }

    pub(crate) fn extent(&self) -> &Extent {
        &self.extent
    }

    pub(crate) fn records(&self) -> impl Iterator<Item = (&EventId, &LogRecord)> {
        self.records.iter()
    }

    pub(crate) fn get(&self, id: EventId) -> Option<&LogRecord> {
        self.records.get(&id)
    }

    fn is_next(&self, id: EventId) -> bool {
        id.index == self.extent.last(id.epoch) + 1
    }

    fn insert(&mut self, record: LogRecord) {
        let id = record.event_id();
        self.extent.0.insert(id.epoch, id.index);
        self.records.insert(id, record);
    }

    /// The name of the next event of an epoch.
    pub(crate) fn next(&self, epoch: u64) -> EventId {
        let index = self.extent.last(epoch) + 1;
        EventId { epoch, index }
    }

    /// Adds an event that this node wrote. If the disk fails it is saved later.
    ///
    /// Should the node stop before that, the name is not used again: a restarted node
    /// writes under a new epoch.
    pub(crate) fn write(&mut self, record: LogRecord) {
        let id = record.event_id();
        self.insert(record);
        self.unsaved.push(id);
        self.save();
    }

    /// Saves what is not on disk yet, in order.
    pub(crate) fn save(&mut self) {
        let Some(&id) = self.unsaved.first() else {
            return;
        };
        let records = self.unsaved.iter().filter_map(|id| self.records.get(id));
        let saved = self.store.append(&records.cloned().collect::<Vec<_>>());
        if self.wrote(id, saved) {
            self.unsaved.clear();
        }
    }

    /// Adds events from another node, and returns those that are new. Any that do not follow
    /// on, or cannot be saved, will be offered again.
    pub(crate) fn accept(&mut self, records: &[LogRecord]) -> Vec<EventId> {
        let mut last: BTreeMap<u64, u64> = BTreeMap::new();
        let follows = |record: &&LogRecord| {
            let id = record.event_id();
            let last = last
                .entry(id.epoch)
                .or_insert_with(|| self.extent.last(id.epoch));
            let next = id.index == *last + 1;
            *last += u64::from(next);
            next
        };
        let news: Vec<_> = records.iter().filter(follows).cloned().collect();
        let Some(first) = news.first().map(LogRecord::event_id) else {
            return Vec::new();
        };
        let saved = self.store.append(&news);
        if !self.wrote(first, saved) {
            return Vec::new();
        }
        let ids = news.iter().map(LogRecord::event_id).collect();
        news.into_iter().for_each(|record| self.insert(record));
        ids
    }

    /// The first events that a log lacks: at most `limit`, and as many as go into one
    /// message.
    pub(crate) fn missing_from(&self, other: &Extent, limit: usize) -> Vec<LogRecord> {
        let missing = self.extent.0.iter().flat_map(|(&epoch, &last)| {
            let index = other.last(epoch).min(last) + 1;
            let end = last + 1;
            self.records
                .range(EventId { epoch, index }..EventId { epoch, index: end })
        });
        let mut room = MESSAGE_BYTES;
        let fits = |(_, record): &(_, &LogRecord)| {
            let left = room.checked_sub(record.encoded_len());
            room = left.unwrap_or_default();
            left.is_some()
        };
        let missing = missing.take(limit).take_while(fits);
        missing.map(|(_, r)| r.clone()).collect()
    }
}
