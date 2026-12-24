use std::collections::BTreeMap;
use std::collections::btree_map::Entry as Place;

use caudalis_proto::EventId;
use caudalis_proto::log::AuditEntry;

use super::{Display, Logged, Station};

/// Something in a history, with an ID that is the same at every site (spec 012, A3).
pub trait Entry {
    /// The ID.
    type Id: Ord;
    /// Its ID.
    fn id(&self) -> Self::Id;
    /// When it was.
    fn at_ms(&self) -> u64;
    /// Do two entries with one ID say the same?
    fn agrees(&self, other: &Self) -> bool;
}

impl Entry for Logged {
    type Id = EventId;
    fn id(&self) -> EventId {
        self.id
    }
    fn at_ms(&self) -> u64 {
        self.at_ms
    }
    fn agrees(&self, other: &Self) -> bool {
        self.event == other.event
    }
}

impl Entry for AuditEntry {
    type Id = (String, u64, u64);
    fn id(&self) -> Self::Id {
        (self.node.clone(), self.start, self.index)
    }
    fn at_ms(&self) -> u64 {
        self.at_ms
    }
    fn agrees(&self, other: &Self) -> bool {
        self == other
    }
}

impl Entry for Display {
    type Id = (String, u64, u64);
    fn id(&self) -> Self::Id {
        (self.field_processor.clone(), self.boot, self.index)
    }
    fn at_ms(&self) -> u64 {
        self.at_ms
    }
    fn agrees(&self, other: &Self) -> bool {
        // If the clock was wrong, each node wrote when it heard of it.
        let same = Self {
            at_ms: other.at_ms,
            ..self.clone()
        };
        same == *other && (self.at_ms == other.at_ms || !self.clock_right)
    }
}

impl Entry for Station {
    type Id = (String, u64);
    fn id(&self) -> Self::Id {
        (self.station.clone(), self.at_ms)
    }
    fn at_ms(&self) -> u64 {
        self.at_ms
    }
    fn agrees(&self, other: &Self) -> bool {
        self == other
    }
}

/// The histories of several sites as one.
#[derive(Clone, Debug, PartialEq)]
pub struct Merged<T> {
    /// Every entry, oldest first.
    pub entries: Vec<T>,
    /// How many of them are there because another with the same ID says something else. That
    /// should never happen (spec 012, A2).
    pub contradictions: usize,
}

/// Takes each ID once, whichever sites have it.
pub fn merge<T: Entry>(sites: impl IntoIterator<Item = Vec<T>>) -> Merged<T> {
    let mut known: BTreeMap<T::Id, Vec<T>> = BTreeMap::new();
    let mut contradictions = 0;
    for entry in sites.into_iter().flatten() {
        match known.entry(entry.id()) {
            Place::Vacant(place) => {
                place.insert(vec![entry]);
            }
            Place::Occupied(mut same) => {
                if !same.get().iter().any(|other| entry.agrees(other)) {
                    contradictions += 1;
                    same.get_mut().push(entry);
                }
            }
        }
    }
    let mut entries: Vec<_> = known.into_values().flatten().collect();
    // Those of one moment stay in the order of their IDs.
    entries.sort_by_key(Entry::at_ms);
    Merged {
        entries,
        contradictions,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn station(name: u8, at_ms: u64, vehicles: u32) -> Station {
        Station {
            station: name.to_string(),
            at_ms,
            vehicles,
            speed_kmh: 80,
            occupancy_permille: 5,
        }
    }

    #[test]
    fn a_contradiction_is_shown_and_counted() {
        let sites = [vec![station(1, 5, 3)], vec![station(1, 5, 4)]];
        let merged = merge(sites);
        assert_eq!(merged.entries, [station(1, 5, 3), station(1, 5, 4)]);
        assert_eq!(merged.contradictions, 1);
    }

    #[test]
    fn a_wrong_clock_makes_no_contradiction() {
        let display = |at_ms, clock_right| Display {
            field_processor: "fp1".into(),
            boot: 1,
            index: 1,
            at_ms,
            clock_right,
            device: "s1".into(),
            value: None,
            faulty: false,
            slot: String::new(),
            plan: String::new(),
            epoch: 0,
            sequence: 0,
        };
        let merged = |a, b| merge([vec![a], vec![b]]).contradictions;
        assert_eq!(merged(display(5, false), display(6, false)), 0);
        assert_eq!(merged(display(5, true), display(6, true)), 1);
        assert_eq!(merged(display(5, true), display(6, false)), 1);
    }

    proptest! {
        /// AC6: whatever each site lacks, the whole is there once and in order, and it does not
        /// matter which site is asked first.
        #[test]
        fn what_one_site_lacks_the_other_has(
            all in prop::collection::btree_map((0..4_u8, 0..50_u64), (any::<bool>(), any::<bool>()), 0..40),
        ) {
            let of = |lacks: fn(&(bool, bool)) -> bool| -> Vec<_> {
                let there = all.iter().filter(|(_, missing)| !lacks(missing));
                there.map(|((name, at), _)| station(*name, *at, 1)).collect()
            };
            // Never missing at both.
            let (a, b) = (of(|m| m.0), of(|m| m.1 && !m.0));
            let one = merge([a.clone(), b.clone()]);
            prop_assert_eq!(one.contradictions, 0);
            prop_assert_eq!(one.entries.len(), all.len());
            prop_assert!(one.entries.is_sorted_by_key(|entry| entry.at_ms));
            prop_assert_eq!(merge([b, a]), one);
        }
    }
}
