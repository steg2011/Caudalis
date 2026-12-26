use caudalis_proto::{Now, Uptime};

pub const DAY_MS: i64 = 86_400_000;
pub const MINUTE_MS: i64 = 60_000;

/// The clock of the controller. Until the master sets it, it is the clock of this machine.
/// The document names no time zone: the time is whatever the master says it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceClock {
    /// What it was set to, and when.
    set: Option<(i64, Uptime)>,
}

impl DeviceClock {
    /// Milliseconds since the start of 1970, in the time that the master keeps.
    pub fn read(self, now: Now) -> i64 {
        let millis = |count: u128| i64::try_from(count).unwrap_or(i64::MAX);
        match self.set {
            None => millis(now.wall.as_millis().into()),
            Some((time, at)) => time.saturating_add(millis(now.uptime.since(at).as_millis())),
        }
    }

    pub fn set(&mut self, time: i64, now: Now) {
        self.set = Some((time, now.uptime));
    }
}

/// The days from the start of 1970 to a date. Years start in March here, so that the leap
/// day comes last.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year
        - 719_468
}

fn date(days: i64) -> (i64, i64, i64) {
    let days = days.saturating_add(719_468);
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day_of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let calendar_month = if month < 10 { month + 3 } else { month - 9 };
    let calendar_year = era * 400 + year + i64::from(calendar_month <= 2);
    (
        calendar_year,
        calendar_month,
        day_of_year - (153 * month + 2) / 5 + 1,
    )
}

/// The day of the week, 0 for Sunday.
pub fn weekday(days: i64) -> u8 {
    u8::try_from(days.saturating_add(4).rem_euclid(7)).unwrap_or(0)
}

/// Reads the time as the messages carry it: day, month, year in two bytes, hours, minutes,
/// seconds. None if there is no such moment.
pub fn from_bytes(bytes: [u8; 7]) -> Option<i64> {
    let [day, month, year @ .., hour, minute, second] = bytes;
    let year = u16::from_be_bytes(year);
    let real = (1..=9999).contains(&year) && (1..=12).contains(&month) && day >= 1;
    if !real || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let start = days(year.into(), month.into(), day.into());
    // The 31st of February comes back as a day in March.
    if date(start) != (year.into(), month.into(), day.into()) {
        return None;
    }
    let seconds = i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    Some(start * DAY_MS + seconds * 1000)
}

/// Writes a moment as the messages carry it.
pub fn to_bytes(time: i64) -> [u8; 7] {
    let (year, month, day) = date(time.div_euclid(DAY_MS));
    let seconds = time.rem_euclid(DAY_MS) / 1000;
    let byte = |value: i64| u8::try_from(value).unwrap_or(0);
    let year = u16::try_from(year.clamp(1, 9999)).unwrap_or(1);
    let [high, low] = year.to_be_bytes();
    [
        byte(day),
        byte(month),
        high,
        low,
        byte(seconds / 3600),
        byte(seconds / 60 % 60),
        byte(seconds % 60),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_days() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(weekday(0), 4, "a Thursday");
        // 28 June 2017 was a Wednesday.
        assert_eq!(weekday(days(2017, 6, 28)), 3);
    }

    #[test]
    fn every_day_comes_back() {
        for day in days(1, 1, 1)..=days(9999, 12, 31) {
            let (y, m, d) = date(day);
            assert_eq!(days(y, m, d), day);
        }
    }

    #[test]
    fn moments_that_do_not_exist() {
        let day = |day, month, year: u16| {
            let [high, low] = year.to_be_bytes();
            from_bytes([day, month, high, low, 1, 2, 3])
        };
        assert!(day(29, 2, 2028).is_some());
        assert!(day(29, 2, 2027).is_none());
        assert!(day(31, 4, 2027).is_none());
        assert!(day(0, 4, 2027).is_none());
        assert!(day(1, 13, 2027).is_none());
        assert!(day(1, 1, 0).is_none());
        assert!(day(1, 1, 10_000).is_none());
        assert!(from_bytes([1, 1, 7, 0xE1, 24, 0, 0]).is_none());
        let moment = [28, 6, 7, 0xE1, 23, 59, 58];
        assert_eq!(from_bytes(moment).map(to_bytes), Some(moment));
    }
}
