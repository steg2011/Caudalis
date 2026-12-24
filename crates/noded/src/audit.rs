use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

use caudalis_proto::log::AuditEntry;
use caudalis_proto::{Bytes, Message, checksum};
use tracing::{error, warn};

/// How large the file may get (spec 012, A5).
const LARGEST: u64 = 16 << 20;
/// Before each entry: its length, and a checksum of the length and the entry. Both are
/// little-endian.
const HEADER: usize = 4 + 8;

/// The entries of the audit log that the database does not have yet, in memory and in a file.
#[derive(Debug)]
pub struct AuditFile {
    file: File,
    waiting: VecDeque<AuditEntry>,
    /// Where the next entry goes.
    end: u64,
    /// What everything that waits would take in the file, together with what is still there.
    size: u64,
    /// Everything that waits is in the file too.
    saved: bool,
    largest: u64,
}

impl AuditFile {
    /// Opens the file, or creates it, and reads what the last program left.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = options.open(path)?;
        // If it is new, its name has to be on disk too.
        if let Some(parent) = path.parent().filter(|parent| *parent != Path::new("")) {
            File::open(parent)?.sync_all()?;
        }
        let bytes = Bytes::from(std::fs::read(path)?);
        let mut waiting = VecDeque::new();
        let mut end = 0;
        while let Some((entry, length)) = read_entry(&bytes.slice(end..)) {
            waiting.push_back(entry);
            end += length;
        }
        if end < bytes.len() {
            let lost = bytes.len() - end;
            warn!(path = %path.display(), lost, "cut off an unfinished audit entry");
        }
        file.set_len(end as u64)?;
        Ok(Self {
            file,
            waiting,
            end: end as u64,
            size: end as u64,
            saved: true,
            largest: LARGEST,
        })
    }

    /// Takes one more entry. False if there is no room for it.
    pub fn add(&mut self, entry: AuditEntry) -> bool {
        let bytes = frame(&entry);
        let size = self.size + bytes.len() as u64;
        if size > self.largest {
            return false;
        }
        self.size = size;
        self.waiting.push_back(entry);
        let written = self
            .file
            .write_all_at(&bytes, self.end)
            .and_then(|()| self.file.sync_data());
        if let Err(error) = written {
            // It is still in memory, and the next one takes its place in the file.
            error!(%error, "cannot save an audit entry");
            self.saved = false;
        } else {
            self.end += bytes.len() as u64;
        }
        true
    }

    /// How many wait.
    pub fn count(&self) -> usize {
        self.waiting.len()
    }

    /// The first of those that wait.
    pub fn first(&self, limit: usize) -> Vec<AuditEntry> {
        self.waiting.iter().take(limit).cloned().collect()
    }

    /// The database has the first ones now.
    pub fn written(&mut self, count: usize) {
        self.waiting.drain(..count.min(self.waiting.len()));
        if self.waiting.is_empty() {
            self.size = 0;
            // Until then they stay in the file. If the program starts again before that, they
            // go to the database twice, which does no harm.
            match self.file.set_len(0) {
                Ok(()) => (self.end, self.saved) = (0, true),
                Err(error) => {
                    self.size = self.end;
                    error!(%error, "cannot empty the file with audit entries");
                }
            }
        }
    }

    /// Whether everything that waits would survive the end of the program.
    pub fn saved(&self) -> bool {
        self.saved
    }
}

fn frame(entry: &AuditEntry) -> Vec<u8> {
    let entry = entry.encode_to_vec();
    // One is a few hundred bytes long.
    let length = u32::try_from(entry.len()).unwrap_or(u32::MAX).to_le_bytes();
    let sum = checksum(&[&length, &entry[..]].concat()).to_le_bytes();
    [&length, &sum[..], &entry].concat()
}

/// The first entry, and how many bytes it takes.
fn read_entry(bytes: &Bytes) -> Option<(AuditEntry, usize)> {
    let length: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    let sum: [u8; 8] = bytes.get(4..HEADER)?.try_into().ok()?;
    let end = HEADER.checked_add(u32::from_le_bytes(length) as usize)?;
    let entry = bytes.get(HEADER..end)?;
    if checksum(&[&length, entry].concat()) != u64::from_le_bytes(sum) {
        return None;
    }
    let entry = AuditEntry::decode(bytes.slice(HEADER..end)).ok()?;
    Some((entry, end))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    struct Place(PathBuf);

    impl Place {
        fn new() -> Self {
            let name = format!("caudalis-audit-{}", caudalis_host::random());
            Self(std::env::temp_dir().join(name))
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn entry(index: u64) -> AuditEntry {
        AuditEntry {
            node: "a1".into(),
            start: 7,
            index,
            ..AuditEntry::default()
        }
    }

    fn indices(file: &AuditFile) -> Vec<u64> {
        file.first(usize::MAX).iter().map(|e| e.index).collect()
    }

    /// AC2: what the database does not have yet survives.
    #[test]
    fn what_waits_is_there_after_a_restart() {
        let place = Place::new();
        let mut file = AuditFile::open(&place.0).unwrap();
        for index in 1..=3 {
            assert!(file.add(entry(index)));
        }
        file.written(1);
        assert_eq!(indices(&file), [2, 3]);
        let mut file = AuditFile::open(&place.0).unwrap();
        // The first goes twice, and the database drops it.
        assert_eq!(indices(&file), [1, 2, 3]);
        assert_eq!(file.first(2).len(), 2);
        file.written(3);
        assert!(file.add(entry(4)) && file.saved());
        assert_eq!(indices(&AuditFile::open(&place.0).unwrap()), [4]);
    }

    #[test]
    fn a_crash_costs_only_the_unfinished_one() {
        let place = Place::new();
        let mut file = AuditFile::open(&place.0).unwrap();
        assert!(file.add(entry(1)) && file.add(entry(2)));
        let whole = std::fs::read(&place.0).unwrap();
        let one = whole.len() / 2;
        for end in 0..whole.len() {
            std::fs::write(&place.0, &whole[..end]).unwrap();
            let expected: &[u64] = if end < one { &[] } else { &[1] };
            let mut file = AuditFile::open(&place.0).unwrap();
            assert_eq!(indices(&file), expected, "{end}");
            assert!(file.add(entry(3)));
            let file = AuditFile::open(&place.0).unwrap();
            assert_eq!(indices(&file).last(), Some(&3));
        }
        for at in 0..whole.len() {
            let mut damaged = whole.clone();
            damaged[at] ^= 0x40;
            std::fs::write(&place.0, &damaged).unwrap();
            let file = AuditFile::open(&place.0).unwrap();
            assert_eq!(indices(&file).len(), usize::from(at >= one), "{at}");
        }
    }

    /// AC5.
    #[test]
    fn the_file_does_not_grow_for_ever() {
        let place = Place::new();
        let mut file = AuditFile::open(&place.0).unwrap();
        file.largest = 100;
        let taken = (1..100).filter(|index| file.add(entry(*index))).count();
        assert!((2..10).contains(&taken), "{taken}");
        assert!(std::fs::metadata(&place.0).unwrap().len() <= 100);
        file.written(taken);
        assert!(file.add(entry(100)));

        // Nor does the memory, if the disk is full.
        file.written(1);
        file.file = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let in_memory = (1..100).filter(|index| file.add(entry(*index))).count();
        assert_eq!(
            (in_memory, file.count(), file.saved()),
            (taken, taken, false)
        );
    }
}
