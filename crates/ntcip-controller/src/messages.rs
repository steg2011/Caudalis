//! The message table (4.3.4, 5.6), but for the row of the message that is displayed.

use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::Uptime;

use crate::codes::{memory, message as status};
use crate::crc::message_checksum;
use crate::multi::LONGEST;
use crate::snmp::Status;

/// There are 255 blank messages, one for each priority (5.6.8.1).
pub const BLANKS: u16 = 255;
/// A permanent message for tests of the sign (3.6.7.1). It is empty where it does not fit.
pub const PERMANENTS: u16 = 1;
pub const TEST: &[u8] = b"TEST";
/// What an OwnerString can hold.
const LONGEST_OWNER: usize = 127;

/// A row of the table. All rows exist all the time.
#[derive(Clone, Debug)]
pub struct Row {
    pub multi: Vec<u8>,
    pub owner: Vec<u8>,
    pub priority: u8,
    /// Reading: it only means something for a valid message (4.3.4.6), and is 0 for others.
    pub crc: u16,
    pub status: u8,
    /// When the state `validating` ends.
    due: Uptime,
}

impl Row {
    /// A row that is not used, or blank. The lowest priority is 1.
    fn empty(status: u8, priority: u8) -> Self {
        Self {
            multi: Vec::new(),
            owner: Vec::new(),
            priority,
            crc: 0,
            status,
            due: Uptime::default(),
        }
    }

    pub fn valid(multi: &[u8], owner: &[u8], priority: u8) -> Self {
        Self {
            multi: multi.to_vec(),
            owner: owner.to_vec(),
            crc: message_checksum(multi),
            ..Self::empty(status::VALID, priority.max(1))
        }
    }
}

/// A memory type and a number.
pub type Place = (u8, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Multi,
    Owner,
    Priority,
}

#[derive(Clone, Debug)]
pub struct Messages {
    /// Those that are not `notUsed`.
    rows: BTreeMap<Place, Row>,
    changeable: u16,
    volatile: u16,
    pub permanent: &'static [u8],
    /// Reading: without a schedule its row is a copy of blank message 1 (5.6.8.1). Its priority
    /// can be set all the same (5.1).
    pub schedule_priority: u8,
    busy: Duration,
}

/// Whether a multi string can be stored at all. It has no null characters (5.6.8.3).
pub fn storable(multi: &[u8]) -> bool {
    multi.len() <= LONGEST && !multi.contains(&0)
}

impl Messages {
    pub fn new(changeable: u16, volatile: u16, busy: Duration) -> Self {
        Self {
            rows: BTreeMap::new(),
            changeable,
            volatile,
            permanent: b"",
            schedule_priority: 1,
            busy,
        }
    }

    /// The highest number of a memory type. 0 if the sign does not have it.
    pub fn count(&self, kind: u8) -> u16 {
        match kind {
            memory::PERMANENT => PERMANENTS,
            memory::CHANGEABLE => self.changeable,
            memory::VOLATILE => self.volatile,
            memory::SCHEDULE => 1,
            memory::BLANK => BLANKS,
            _ => 0,
        }
    }

    /// The row at a place that exists.
    pub fn get(&self, place: Place) -> Row {
        match place {
            (memory::PERMANENT, _) => Row::valid(self.permanent, b"", 1),
            (memory::SCHEDULE, _) => Row::empty(status::VALID, self.schedule_priority),
            (memory::BLANK, number) => {
                Row::empty(status::VALID, u8::try_from(number).unwrap_or(u8::MAX))
            }
            _ => self
                .rows
                .get(&place)
                .cloned()
                .unwrap_or_else(|| Row::empty(status::NOT_USED, 1)),
        }
    }

    /// Those of a memory type that are valid.
    pub fn stored(&self, kind: u8) -> u16 {
        let valid = |(place, row): &(&Place, &Row)| place.0 == kind && row.status == status::VALID;
        let count = self.rows.iter().filter(valid).count();
        u16::try_from(count).unwrap_or(u16::MAX)
    }

    /// Every row can have the longest string, so there is never too little memory.
    pub fn free(&self, kind: u8) -> u32 {
        let of_kind = self.rows.iter().filter(|(place, _)| place.0 == kind);
        let used: usize = of_kind.map(|(_, row)| row.multi.len()).sum();
        u32::from(self.count(kind)) * LONGEST as u32 - used as u32
    }

    /// Changes a row that is `modifying`.
    pub fn set(&mut self, place: Place, column: Column, value: &[u8]) -> Result<(), Status> {
        let row = self
            .rows
            .get_mut(&place)
            .filter(|row| row.status == status::MODIFYING)
            .ok_or(Status::GenErr)?;
        match (column, value) {
            (Column::Multi, _) if storable(value) => row.multi = value.to_vec(),
            (Column::Owner, _) if value.len() <= LONGEST_OWNER && value.is_ascii() => {
                row.owner = value.to_vec();
            }
            (Column::Priority, &[priority]) if priority > 0 => row.priority = priority,
            _ => return Err(Status::BadValue),
        }
        Ok(())
    }

    /// The state machine of 4.3.4. The rows that nobody can write are valid for ever.
    pub fn set_status(&mut self, place: Place, value: i64, now: Uptime) -> Result<(), Status> {
        let writable = matches!(place.0, memory::CHANGEABLE | memory::VOLATILE);
        match (self.get(place).status, value) {
            _ if !writable => return Err(Status::BadValue),
            (_, status::NOT_USED_REQ) => {
                self.rows.remove(&place);
            }
            (
                status::NOT_USED | status::MODIFYING | status::VALID | status::ERROR,
                status::MODIFY_REQ,
            ) => {
                let row = self
                    .rows
                    .entry(place)
                    .or_insert_with(|| Row::empty(status::MODIFYING, 1));
                row.status = status::MODIFYING;
                row.crc = 0;
            }
            (status::MODIFYING, status::VALIDATE_REQ) => {
                if let Some(row) = self.rows.get_mut(&place) {
                    row.status = status::VALIDATING;
                    row.due = now + self.busy;
                }
            }
            _ => return Err(Status::BadValue),
        }
        Ok(())
    }

    pub fn clear(&mut self, kind: u8) {
        self.rows.retain(|place, _| place.0 != kind);
    }

    /// The next row whose check will be over, and when.
    pub fn next_due(&self) -> Option<(Uptime, Place)> {
        self.rows
            .iter()
            .filter(|(_, row)| row.status == status::VALIDATING)
            .map(|(place, row)| (row.due, *place))
            .min()
    }

    pub fn finish(&mut self, place: Place, valid: bool) {
        if let Some(row) = self.rows.get_mut(&place) {
            if valid {
                row.status = status::VALID;
                row.crc = message_checksum(&row.multi);
            } else {
                row.status = status::ERROR;
            }
        }
    }

    /// The place for a message from the panel at the sign: the last one that is free, or simply
    /// the last one, in volatile memory if there is any.
    pub fn place_for_local(&self) -> Option<Place> {
        let kind = [memory::VOLATILE, memory::CHANGEABLE]
            .into_iter()
            .find(|kind| self.count(*kind) > 0)?;
        let last = self.count(kind);
        let free = (1..=last)
            .rev()
            .find(|number| !self.rows.contains_key(&(kind, *number)));
        Some((kind, free.unwrap_or(last)))
    }

    pub fn insert(&mut self, place: Place, row: Row) {
        self.rows.insert(place, row);
    }
}
