use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use caudalis_core::{LogStore, LogStoreError, StoredLog, checksum};
use caudalis_proto::log::journal_entry::Entry;
use caudalis_proto::log::{self, JournalEntry, LogRecord, Try};
use caudalis_proto::{Bytes, EventId, Message};
use tracing::{error, warn};

/// Before each entry: its length and its checksum, both little-endian.
const HEADER: usize = 4 + 8;

/// A node's copy of the event log, as one file that only grows (spec 005, A12).
#[derive(Debug)]
pub struct LogFile {
    open: Mutex<OpenFile>,
}

#[derive(Debug)]
struct OpenFile {
    file: File,
    path: PathBuf,
    /// Where the next entry goes. Anything after it is left of an entry that failed.
    end: u64,
}

impl LogFile {
    /// Opens the file, or creates it. Cuts off what a crash or damage has made unreadable.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = options.open(path)?;
        if let Some(parent) = path.parent().filter(|p| *p != Path::new("")) {
            // If it is new, its name has to be on disk too.
            File::open(parent)?.sync_all()?;
        }
        let bytes = fs::read(path)?;
        let (entries, rest) = split(&bytes);
        let end: usize = entries.iter().map(|entry| HEADER + entry.len()).sum();
        match rest {
            Rest::Nothing => {}
            Rest::CutShort => warn!(path = %path.display(), "dropped an unfinished entry"),
            Rest::Damaged => {
                let kept = path.with_extension(format!("damaged-at-{end}"));
                fs::write(&kept, &bytes)?;
                error!(path = %path.display(), kept = %kept.display(), "event log damaged");
            }
        }
        file.set_len(end as u64)?;
        file.sync_all()?;
        Ok(Self {
            open: Mutex::new(OpenFile {
                file,
                path: path.to_owned(),
                end: end as u64,
            }),
        })
    }

    /// Without `sync` the entry outlives this process, but not a power failure.
    fn write(&self, entry: Entry, sync: bool) -> Result<(), LogStoreError> {
        let entry = JournalEntry { entry: Some(entry) }.encode_to_vec();
        let mut bytes = Vec::with_capacity(HEADER + entry.len());
        bytes.extend((entry.len() as u32).to_le_bytes());
        bytes.extend(checksum(&entry).to_le_bytes());
        bytes.extend(entry);
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let end = open.end;
        let written = open.file.write_all_at(&bytes, end);
        let sync = |()| if sync { open.file.sync_data() } else { Ok(()) };
        match written.and_then(sync) {
            Ok(()) => {
                open.end += bytes.len() as u64;
                Ok(())
            }
            Err(error) => {
                // The next entry goes to the same place. Should the process stop before
                // that, half an entry does no harm.
                let _ = open.file.set_len(end);
                Err(failed(error))
            }
        }
    }
}

fn failed(error: impl ToString) -> LogStoreError {
    LogStoreError(error.to_string())
}

impl LogStore for LogFile {
    fn load(&self) -> Result<StoredLog, LogStoreError> {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let bytes = fs::read(&open.path).map_err(failed)?;
        let mut records = Vec::new();
        let mut tries = BTreeMap::new();
        for entry in split(&bytes).0 {
            let entry = JournalEntry::decode(Bytes::copy_from_slice(entry)).map_err(failed)?;
            match entry.entry {
                Some(Entry::Record(record)) => {
                    // Until it says otherwise, nothing is known of it but that it is there.
                    tries.entry(record.event_id()).or_insert(0);
                    records.push(record);
                }
                Some(Entry::Trying(Try { event, attempt })) => {
                    tries.insert(id(event), attempt);
                }
                Some(Entry::Processed(event)) => drop(tries.remove(&id(Some(event)))),
                // From a later release. It is still there after the next upgrade.
                None => {}
            }
        }
        tries.retain(|_, attempt| *attempt > 0);
        Ok(StoredLog { records, tries })
    }

    fn append(&self, record: &LogRecord) -> Result<(), LogStoreError> {
        self.write(Entry::Record(record.clone()), true)
    }

    fn trying(&self, event: EventId, attempt: u32) -> Result<(), LogStoreError> {
        let event = Some(event.into());
        // The count is there to survive an event that kills the process, and no more.
        self.write(Entry::Trying(Try { event, attempt }), false)
    }

    fn processed(&self, event: EventId) -> Result<(), LogStoreError> {
        self.write(Entry::Processed(event.into()), false)
    }
}

fn id(event: Option<log::EventId>) -> EventId {
    let log::EventId { epoch, index } = event.unwrap_or_default();
    EventId { epoch, index }
}

/// What follows the last good entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rest {
    Nothing,
    CutShort,
    Damaged,
}

/// Splits a file into its entries, up to the first that is not whole.
fn split(mut bytes: &[u8]) -> (Vec<&[u8]>, Rest) {
    let mut entries = Vec::new();
    while !bytes.is_empty() {
        let Some((length, rest)) = bytes.split_first_chunk::<4>() else {
            return (entries, Rest::CutShort);
        };
        let Some((sum, rest)) = rest.split_first_chunk::<8>() else {
            return (entries, Rest::CutShort);
        };
        let length = u32::from_le_bytes(*length) as usize;
        let Some((entry, rest)) = rest.split_at_checked(length) else {
            return (entries, Rest::CutShort);
        };
        if checksum(entry) != u64::from_le_bytes(*sum) {
            return (entries, Rest::Damaged);
        }
        entries.push(entry);
        bytes = rest;
    }
    (entries, Rest::Nothing)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let name = format!("caudalis-log-{}", caudalis_host::random());
            let dir = std::env::temp_dir().join(name);
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("events.log")
        }

        fn count(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn event(index: u64) -> EventId {
        EventId { epoch: 1, index }
    }

    fn record(index: u64) -> LogRecord {
        LogRecord {
            id: Some(event(index).into()),
            event: vec![index as u8; 40].into(),
        }
    }

    fn write_three(path: &Path) {
        let file = LogFile::open(path).unwrap();
        for index in 1..=3 {
            file.append(&record(index)).unwrap();
        }
    }

    fn stored(path: &Path) -> StoredLog {
        LogFile::open(path).unwrap().load().unwrap()
    }

    #[test]
    fn keeps_events_and_tries_over_a_restart() {
        let dir = Dir::new();
        assert_eq!(stored(&dir.file()), StoredLog::default());
        write_three(&dir.file());
        let file = LogFile::open(&dir.file()).unwrap();
        for attempt in 1..=2 {
            file.trying(event(1), attempt).unwrap();
            file.trying(event(2), attempt).unwrap();
        }
        file.processed(event(1)).unwrap();
        let expected = StoredLog {
            records: (1..=3).map(record).collect(),
            tries: [(event(2), 2)].into(),
        };
        assert_eq!(file.load().unwrap(), expected);
        assert_eq!(stored(&dir.file()), expected);
    }

    /// AC9: a crash can cut the file anywhere.
    #[test]
    fn half_an_entry_is_dropped_and_written_over() {
        let dir = Dir::new();
        write_three(&dir.file());
        let whole = fs::read(dir.file()).unwrap();
        let each = whole.len() / 3;
        for length in 0..whole.len() {
            fs::write(dir.file(), &whole[..length]).unwrap();
            let left = length / each;
            assert_eq!(stored(&dir.file()).records.len(), left);
            let file = LogFile::open(&dir.file()).unwrap();
            file.append(&record(9)).unwrap();
            let records = stored(&dir.file()).records;
            assert_eq!(records.len(), left + 1);
            assert_eq!(records.last(), Some(&record(9)));
        }
        // It happens. Nobody needs the remains.
        assert_eq!(dir.count(), 1);
    }

    /// AC9.
    #[test]
    fn damage_is_kept_aside_and_everything_before_it_used() {
        let dir = Dir::new();
        write_three(&dir.file());
        let mut bytes = fs::read(dir.file()).unwrap();
        let second = bytes.len() / 3 + HEADER + 5;
        bytes[second] ^= 0x10;
        fs::write(dir.file(), &bytes).unwrap();
        assert_eq!(stored(&dir.file()).records, [record(1)]);
        let kept = dir.0.join(format!("events.damaged-at-{}", bytes.len() / 3));
        assert_eq!(fs::read(kept).unwrap(), bytes);
        assert_eq!(dir.count(), 2);
    }
}
