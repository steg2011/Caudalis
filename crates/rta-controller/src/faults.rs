use std::collections::VecDeque;

use crate::codes::fault;

/// The faults of a sign or of the controller itself.
#[derive(Clone, Debug, Default)]
pub struct Faults {
    active: Vec<u8>,
    shown: u8,
}

impl Faults {
    /// The error code in the status (3.6.3.7).
    pub fn shown(&self) -> u8 {
        self.shown
    }

    pub fn has(&self, code: u8) -> bool {
        self.active.contains(&code)
    }

    pub fn active(&self) -> &[u8] {
        &self.active
    }

    /// Adds a fault. Returns false if it was there already.
    pub fn begin(&mut self, code: u8) -> bool {
        let new = !self.has(code);
        if new {
            self.active.push(code);
            self.shown = code;
        }
        new
    }

    /// Takes a fault away. Returns false if there was none.
    pub fn end(&mut self, code: u8) -> bool {
        let there = self.has(code);
        if there {
            self.active.retain(|other| *other != code);
            self.show_a_change();
        }
        there
    }

    /// Each change must show in the error code, so that the master fetches the log. Where no
    /// other code is left to show, there is a special one.
    pub fn show_a_change(&mut self) {
        let mut others = self.active.iter().rev();
        self.shown = match others.find(|code| **code != self.shown) {
            Some(code) => *code,
            None if self.active.is_empty() => 0,
            None => fault::SAME_AS_BEFORE,
        };
    }
}

/// An entry of the fault log (3.6.3.26).
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// The sign, or 0 for the controller.
    pub device: u8,
    pub number: u8,
    /// As the messages carry it.
    pub time: [u8; 7],
    pub code: u8,
    pub onset: bool,
}

/// The last twenty faults and clearances.
#[derive(Clone, Debug, Default)]
pub struct FaultLog {
    entries: VecDeque<Entry>,
    next: u8,
}

impl FaultLog {
    const MOST: usize = 20;

    pub fn add(&mut self, device: u8, code: u8, onset: bool, time: [u8; 7]) {
        self.entries.truncate(Self::MOST - 1);
        self.entries.push_front(Entry {
            device,
            number: self.next,
            time,
            code,
            onset,
        });
        self.next = self.next.wrapping_add(1);
    }

    /// The latest first.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = &Entry> {
        self.entries.iter()
    }

    /// Empties it. The numbers of the entries start at zero again: the document says that a
    /// log starts there.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_change_shows() {
        let mut faults = Faults::default();
        assert!(faults.begin(7) && faults.begin(0x0B) && !faults.begin(7));
        assert_eq!(faults.shown(), 0x0B);
        // The other fault is shown already, so its code would not say that anything changed.
        assert!(faults.end(7) && !faults.end(7));
        assert_eq!(faults.shown(), 0xFF);
        faults.begin(9);
        faults.end(9);
        assert_eq!(faults.shown(), 0x0B);
        faults.end(0x0B);
        assert_eq!(faults.shown(), 0);
    }
}
