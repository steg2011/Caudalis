use std::cell::RefCell;
use std::rc::Rc;

use caudalis_core::{LogStore, LogStoreError, StoredLog};
use caudalis_proto::EventId;
use caudalis_proto::log::LogRecord;

/// An event with these bytes in it kills the process that tries it.
pub const DEADLY: &[u8] = b"DEADLY";

/// The disk with a site node's copy of the event log. Clones share the same contents, so it
/// outlives the node.
#[derive(Clone, Debug, Default)]
pub struct SimLogDisk(Rc<RefCell<Disk>>);

#[derive(Debug, Default)]
struct Disk {
    stored: StoredLog,
    full: bool,
    /// The release on this node is not harmed by a deadly event.
    immune: bool,
    /// The event that killed the process. Only the simulator has yet to notice.
    killed_by: Option<EventId>,
}

pub(crate) fn deadly(record: &LogRecord) -> bool {
    let mut windows = record.event.windows(DEADLY.len());
    windows.any(|bytes| bytes == DEADLY)
}

impl SimLogDisk {
    /// Makes every write fail, or work again.
    pub fn set_full(&self, full: bool) {
        self.0.borrow_mut().full = full;
    }

    /// Makes deadly events harmless on this node, as they are to a release without the bug.
    pub fn set_immune(&self) {
        self.0.borrow_mut().immune = true;
    }

    pub(crate) fn immune(&self) -> bool {
        self.0.borrow().immune
    }

    /// Returns the event that killed the process, if one did.
    pub(crate) fn take_killer(&self) -> Option<EventId> {
        self.0.borrow_mut().killed_by.take()
    }

    fn write(&self, change: impl FnOnce(&mut Disk)) -> Result<(), LogStoreError> {
        let mut disk = self.0.borrow_mut();
        if disk.full {
            return Err(LogStoreError("disk full".into()));
        }
        if disk.killed_by.is_some() {
            return Err(LogStoreError("the process is dead".into()));
        }
        change(&mut disk);
        Ok(())
    }
}

impl LogStore for SimLogDisk {
    fn load(&self) -> Result<StoredLog, LogStoreError> {
        Ok(self.0.borrow().stored.clone())
    }

    fn append(&self, records: &[LogRecord]) -> Result<(), LogStoreError> {
        self.write(|disk| disk.stored.records.extend_from_slice(records))
    }

    fn trying(&self, event: EventId, attempt: u32) -> Result<(), LogStoreError> {
        self.write(|disk| {
            disk.stored.tries.insert(event, attempt);
            let mut records = disk.stored.records.iter();
            let record = records.find(|record| record.event_id() == event);
            if !disk.immune && record.is_some_and(deadly) {
                disk.killed_by = Some(event);
            }
        })
    }

    fn processed(&self, event: EventId) -> Result<(), LogStoreError> {
        self.write(|disk| {
            disk.stored.tries.remove(&event);
        })
    }
}
