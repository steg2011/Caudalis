use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use caudalis_core::{LogStore, LogStoreError, StoredLog};
use caudalis_proto::log::journal_entry::Entry;
use caudalis_proto::log::{self, JournalEntry, LogRecord, Try};
use caudalis_proto::{Bytes, EventId, Message, checksum};
use tracing::{error, warn};

/// Before each entry: its length, a checksum of the length, and a checksum of the entry. All
/// are little-endian.
const HEADER: usize = 4 + 4 + 8;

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
    /// Up to here everything is on the disk.
    synced: u64,
    /// What comes after that.
    unsynced: Vec<u8>,
    /// The last attempt to write or sync failed. The kernel then forgets what it could not
    /// write and reports no further error, so everything unsynced has to be written again.
    failed: bool,
}

impl OpenFile {
    fn write(&mut self, bytes: &[u8], sync: bool) -> io::Result<()> {
        let sync = sync || self.failed;
        let written = if self.failed {
            let again = [&self.unsynced, bytes].concat();
            self.file.write_all_at(&again, self.synced)
        } else {
            self.file.write_all_at(bytes, self.end)
        };
        let result = written.and_then(|()| if sync { self.file.sync_data() } else { Ok(()) });
        self.failed = result.is_err();
        if self.failed {
            // The next entry goes to the same place. Should the process stop before that,
            // half an entry does no harm.
            let _ = self.file.set_len(self.end);
            return result;
        }
        self.end += bytes.len() as u64;
        if sync {
            self.synced = self.end;
            self.unsynced.clear();
        } else {
            self.unsynced.extend(bytes);
        }
        Ok(())
    }
}

impl LogFile {
    /// Opens the file, or creates it. Cuts off what a crash or damage has made unreadable.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = options.open(path)?;
        // If it is new, its name has to be on disk too.
        sync_name(path)?;
        let bytes = fs::read(path)?;
        let (entries, rest) = split(&bytes);
        let end: usize = entries.iter().map(|entry| HEADER + entry.len()).sum();
        match rest {
            Rest::Nothing => {}
            Rest::CutShort => warn!(path = %path.display(), "dropped an unfinished entry"),
            Rest::Damaged => {
                let kept = path.with_extension(format!("damaged-at-{end}"));
                fs::write(&kept, &bytes)?;
                // Both the copy and its name, before the original is cut.
                File::open(&kept)?.sync_all()?;
                sync_name(path)?;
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
                synced: end as u64,
                unsynced: Vec::new(),
                failed: false,
            }),
        })
    }

    /// Without `sync` the entries outlive this process, but not a power failure.
    fn write(
        &self,
        entries: impl IntoIterator<Item = Entry>,
        sync: bool,
    ) -> Result<(), LogStoreError> {
        let mut bytes = Vec::new();
        for entry in entries {
            let entry = JournalEntry { entry: Some(entry) }.encode_to_vec();
            let length = (entry.len() as u32).to_le_bytes();
            bytes.extend(length);
            bytes.extend(short_sum(length).to_le_bytes());
            bytes.extend(checksum(&entry).to_le_bytes());
            bytes.extend(entry);
        }
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.write(&bytes, sync).map_err(failed)
    }
}

/// Syncs the directory that a file is in.
fn sync_name(path: &Path) -> io::Result<()> {
    match path.parent().filter(|parent| *parent != Path::new("")) {
        Some(parent) => File::open(parent)?.sync_all(),
        None => File::open(".")?.sync_all(),
    }
}

/// The checksum of a length.
fn short_sum(length: [u8; 4]) -> u32 {
    checksum(&length) as u32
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

    fn append(&self, records: &[LogRecord]) -> Result<(), LogStoreError> {
        self.write(records.iter().cloned().map(Entry::Record), true)
    }

    fn trying(&self, event: EventId, attempt: u32) -> Result<(), LogStoreError> {
        let event = Some(event.into());
        // The count is there to survive an event that kills the process, and no more.
        self.write([Entry::Trying(Try { event, attempt })], false)
    }

    fn processed(&self, event: EventId) -> Result<(), LogStoreError> {
        self.write([Entry::Processed(event.into())], false)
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
        let Some((length_sum, rest)) = rest.split_first_chunk::<4>() else {
            return (entries, Rest::CutShort);
        };
        // A wrong length could pass for an entry that was cut short.
        if short_sum(*length) != u32::from_le_bytes(*length_sum) {
            return (entries, Rest::Damaged);
        }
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
            file.append(&[record(index)]).unwrap();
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
            file.append(&[record(9)]).unwrap();
            let records = stored(&dir.file()).records;
            assert_eq!(records.len(), left + 1);
            assert_eq!(records.last(), Some(&record(9)));
        }
        // It happens. Nobody needs the remains.
        assert_eq!(dir.count(), 1);
    }

    /// AC9, whichever byte of the second entry is damaged.
    #[test]
    fn damage_is_kept_aside_and_everything_before_it_used() {
        let dir = Dir::new();
        write_three(&dir.file());
        let whole = fs::read(dir.file()).unwrap();
        let each = whole.len() / 3;
        let kept = dir.0.join(format!("events.damaged-at-{each}"));
        for index in each..2 * each {
            let mut bytes = whole.clone();
            bytes[index] ^= 0x80;
            fs::write(dir.file(), &bytes).unwrap();
            assert_eq!(stored(&dir.file()).records, [record(1)], "byte {index}");
            assert_eq!(fs::read(&kept).unwrap(), bytes);
            fs::remove_file(&kept).unwrap();
        }
    }

    /// After a failed sync, what was not on the disk yet is written once more.
    #[test]
    fn a_failure_loses_nothing() {
        let dir = Dir::new();
        write_three(&dir.file());
        let file = LogFile::open(&dir.file()).unwrap();
        file.trying(event(1), 1).unwrap();
        file.trying(event(2), 1).unwrap();
        // The file cannot be written through this descriptor.
        let good = {
            let mut open = file.open.lock().unwrap();
            std::mem::replace(&mut open.file, File::open(dir.file()).unwrap())
        };
        assert!(file.append(&[record(4)]).is_err());
        assert!(file.processed(event(1)).is_err());
        // What the kernel had not written is gone.
        good.set_len(file.open.lock().unwrap().synced).unwrap();
        file.open.lock().unwrap().file = good;
        file.append(&[record(4), record(5)]).unwrap();
        let expected = StoredLog {
            records: (1..=5).map(record).collect(),
            tries: [(event(1), 1), (event(2), 1)].into(),
        };
        assert_eq!(stored(&dir.file()), expected);
    }
}
