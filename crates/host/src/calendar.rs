/// A moment as people write it, in UTC.
pub fn utc(at_ms: u64) -> String {
    let (day, ms) = (at_ms / 86_400_000, at_ms % 86_400_000);
    let (hour, minute) = (ms / 3_600_000, ms / 60_000 % 60);
    let (second, ms) = (ms / 1_000 % 60, ms % 1_000);
    let date = date(day);
    format!("{date} {hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// The date that is this many days after 1970 began, as people write it.
pub fn date(day: u64) -> String {
    let (year, month, date) = civil(day);
    format!("{year:04}-{month:02}-{date:02}")
}

/// Every 400 years have the same days.
fn civil(day: u64) -> (u64, u64, u64) {
    // Counted from March, a leap day is the last of its year.
    let day = day.saturating_add(719_468);
    let (era, day) = (day / 146_097, day % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    (era * 400 + year + next, month, date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right() {
        for (at_ms, expected) in [
            (0, "1970-01-01 00:00:00.000Z"),
            (951_782_400_000, "2000-02-29 00:00:00.000Z"),
            (1_798_761_599_999, "2026-12-31 23:59:59.999Z"),
            (1_798_761_600_000, "2027-01-01 00:00:00.000Z"),
            (4_107_542_400_000, "2100-03-01 00:00:00.000Z"),
        ] {
            assert_eq!(utc(at_ms), expected);
        }
        // Each day comes after the one before.
        let mut last = civil(0);
        for day in 1..200_000 {
            let next = civil(day);
            let (year, month, date) = last;
            let follows = next == (year, month, date + 1)
                || (date >= 28 && next == (year, month + 1, 1))
                || (month == 12 && date == 31 && next == (year + 1, 1, 1));
            assert!(follows, "{last:?} {next:?}");
            last = next;
        }
    }
}
