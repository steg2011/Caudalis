use crate::calendar::{DAY_MS, MINUTE_MS, weekday};
use crate::codes::Refusal;
use crate::message::definitions;

const DAY_MINUTES: u16 = 24 * 60;
const WEEK_MINUTES: u16 = 7 * DAY_MINUTES;

/// What a plan or a command can put on a sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Blank,
    Frame(u8),
    Message(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    item: Item,
    /// Minutes after midnight.
    start: u16,
    /// Minutes, at most a day.
    length: u16,
}

/// A stored plan (3.6.3.14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub revision: u8,
    /// Bit 0 for Sunday.
    days: u8,
    entries: Vec<Entry>,
}

impl Plan {
    /// Reads the message that sets it, and returns its number too.
    pub fn read(message: &[u8]) -> Result<(u8, Self), Refusal> {
        let [_, id, revision, days, list @ ..] = message else {
            return Err(Refusal::Length);
        };
        let list = definitions::<6>(list)?;
        // Without a day it would never run, and bit 8 is unused.
        if *id == 0 || !(1..=0x7F).contains(days) {
            return Err(Refusal::Syntax);
        }
        let entries = list.iter().map(entry).collect::<Result<_, _>>()?;
        let plan = Self {
            revision: *revision,
            days: *days,
            entries,
        };
        // Only one entry can be shown at a time, and the document does not say which.
        let mut times = plan.times();
        while let Some(time) = times.pop() {
            if times.iter().any(|other| overlap(time, *other)) {
                return Err(Refusal::Overlay);
            }
        }
        Ok((*id, plan))
    }

    pub fn items(&self) -> impl Iterator<Item = Item> {
        self.entries.iter().map(|entry| entry.item)
    }

    /// Start and length of each time that it runs, in minutes of the week.
    fn times(&self) -> Vec<(u16, u16)> {
        let days = (0..7).filter(|day| self.days >> day & 1 == 1);
        days.flat_map(|day| {
            let on_day = move |entry: &Entry| (day * DAY_MINUTES + entry.start, entry.length);
            self.entries.iter().map(on_day)
        })
        .collect()
    }

    /// Whether both would run at some moment.
    pub fn overlaps(&self, other: &Self) -> bool {
        let others = other.times();
        self.times()
            .iter()
            .any(|time| others.iter().any(|other| overlap(*time, *other)))
    }

    /// What it shows at a time of the clock of the controller, and since when. None if it does
    /// not run then.
    pub fn at(&self, time: i64) -> Option<(Item, i64)> {
        let today = time.div_euclid(DAY_MS);
        [today, today.saturating_sub(1)]
            .into_iter()
            .filter(|day| self.days >> weekday(*day) & 1 == 1)
            .find_map(|day| {
                self.entries.iter().find_map(|entry| {
                    let start = day
                        .saturating_mul(DAY_MS)
                        .saturating_add(i64::from(entry.start) * MINUTE_MS);
                    let end = start.saturating_add(i64::from(entry.length) * MINUTE_MS);
                    (start..end).contains(&time).then_some((entry.item, start))
                })
            })
    }
}

fn entry(bytes: &[u8; 6]) -> Result<Entry, Refusal> {
    let [kind, id, start_hour, start_minute, stop_hour, stop_minute] = *bytes;
    let item = match (kind, id) {
        (1 | 2, 0) => Item::Blank,
        (1, id) => Item::Frame(id),
        (2, id) => Item::Message(id),
        _ => return Err(Refusal::Syntax),
    };
    if start_hour > 23 || stop_hour > 23 || start_minute > 59 || stop_minute > 59 {
        return Err(Refusal::Syntax);
    }
    let start = u16::from(start_hour) * 60 + u16::from(start_minute);
    let stop = u16::from(stop_hour) * 60 + u16::from(stop_minute);
    // The stop follows the start: from 20:00 to 20:00 is a whole day.
    let length = if stop > start {
        stop - start
    } else {
        stop + DAY_MINUTES - start
    };
    Ok(Entry {
        item,
        start,
        length,
    })
}

/// Whether two times of the week meet. The week is a circle.
fn overlap((a, a_length): (u16, u16), (b, b_length): (u16, u16)) -> bool {
    let after = |from: u16, to: u16| (to + WEEK_MINUTES - from) % WEEK_MINUTES;
    after(a, b) < a_length || after(b, a) < b_length
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * MINUTE_MS;

    fn plan(days: u8, entries: &[u8]) -> Result<Plan, Refusal> {
        let bytes = [&[0x0D, 1, 1, days], entries, &[0]].concat();
        Plan::read(&bytes).map(|(_, plan)| plan)
    }

    /// As in the example of 3.6.3.14, a whole day that begins at eight in the evening, twice a week.
    #[test]
    fn the_stop_follows_the_start() {
        let plan = plan(0b1010, &[1, 9, 20, 0, 20, 0]).unwrap();
        // Day 4 of 1970 was a Monday, the 5th of January.
        let at = |day: i64, hour: i64| plan.at(day * DAY_MS + hour * HOUR).map(|(item, _)| item);
        for (day, hour, on) in [
            (4, 19, false),
            (4, 20, true),
            (5, 19, true),
            (5, 20, false),
            (6, 20, true),
            (7, 19, true),
            (7, 20, false),
        ] {
            assert_eq!(at(day, hour), on.then_some(Item::Frame(9)), "{day} {hour}");
        }
    }

    #[test]
    fn times_that_meet_are_refused() {
        let nights = [1, 1, 22, 0, 6, 0];
        // The night of Saturday runs into Sunday, and the week starts again.
        let sunday_and_saturday = 0b100_0001;
        let early = [1, 2, 5, 0, 7, 0];
        let both = [nights, early].concat();
        assert_eq!(plan(sunday_and_saturday, &both), Err(Refusal::Overlay));
        // On Mondays alone, the early hours are before the night.
        assert!(plan(0b10, &both).is_ok());
        let next = [nights, [1, 2, 6, 0, 7, 0]].concat();
        let (next, early) = (plan(0x7F, &next).unwrap(), plan(0x7F, &early).unwrap());
        assert!(next.overlaps(&early));
        assert!(
            !plan(0x7F, &nights)
                .unwrap()
                .overlaps(&plan(0x7F, &[2, 0, 6, 0, 22, 0]).unwrap())
        );
    }

    #[test]
    fn values_out_of_range() {
        for (days, entry) in [
            (0, [1, 1, 0, 0, 1, 0]),
            (0x80, [1, 1, 0, 0, 1, 0]),
            (1, [3, 1, 0, 0, 1, 0]),
            (1, [1, 1, 24, 0, 1, 0]),
            (1, [1, 1, 0, 60, 1, 0]),
            (1, [1, 1, 0, 0, 24, 0]),
            (1, [1, 1, 0, 0, 1, 60]),
        ] {
            assert_eq!(plan(days, &entry), Err(Refusal::Syntax), "{entry:?}");
        }
    }
}
