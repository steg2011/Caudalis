use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;
use std::time::Duration;

use caudalis_host::{BadSettings, Line, date, read_settings, utc};
use caudalis_proto::{Now, SiteId, Timestamp, Uptime};

use crate::{Outcome, Trouble};

const DAY_MS: u64 = 86_400_000;
/// How much to keep (spec 013, A6).
const DAYS: usize = 400;
const INTERRUPTIONS: usize = 1_000;
/// After so long without a probe, nobody knows what happened in between.
const GAP: Duration = Duration::from_secs(10);

/// What was measured on one UTC day.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Day {
    /// How many probes there were. A whole day has 86,400.
    pub probes: u64,
    /// How many of them failed.
    pub failed: u64,
    /// How many were answered through each site.
    pub ways: BTreeMap<SiteId, u64>,
}

impl Day {
    fn add(&mut self, other: &Self) {
        self.probes = self.probes.saturating_add(other.probes);
        self.failed = self.failed.saturating_add(other.failed);
        for (site, count) in &other.ways {
            let sum = self.ways.entry(site.clone()).or_default();
            *sum = sum.saturating_add(*count);
        }
    }
}

/// How an interruption ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// It goes on.
    Open,
    /// A probe succeeded again.
    Over,
    /// Nobody was measuring any more. It may have lasted longer.
    Unseen,
}

/// A time in which every probe failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interruption {
    /// When the first probe was sent that failed.
    pub from: Timestamp,
    /// From then to the first that succeeded, or to the latest that failed.
    pub lasted: Duration,
    /// How it ended.
    pub end: End,
    /// Why the first one failed.
    pub trouble: Trouble,
}

/// What was measured so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    days: BTreeMap<u64, Day>,
    /// Oldest first. Only the last may be open.
    interruptions: VecDeque<Interruption>,
    /// When the open interruption began.
    began: Uptime,
    /// When the latest probe was sent.
    latest: Option<Uptime>,
}

impl Report {
    /// Each day that something was measured on, as days after 1970 began.
    pub fn days(&self) -> &BTreeMap<u64, Day> {
        &self.days
    }

    /// The interruptions, oldest first.
    pub fn interruptions(&self) -> &VecDeque<Interruption> {
        &self.interruptions
    }

    /// Counts a probe that was sent at this time. Returns an interruption that has begun or
    /// ended with it.
    pub fn record(&mut self, sent: Now, outcome: &Outcome) -> Option<Interruption> {
        let before = self.latest.replace(sent.uptime);
        if before.is_some_and(|before| sent.uptime.since(before) > GAP) {
            self.lose_sight();
        }
        let day = self.days.entry(sent.wall.as_millis() / DAY_MS).or_default();
        day.probes += 1;
        match &outcome.result {
            Ok(ways) => {
                for site in ways.iter().collect::<BTreeSet<_>>() {
                    *day.ways.entry(site.clone()).or_default() += 1;
                }
            }
            Err(_) => day.failed += 1,
        }
        while self.days.len() > DAYS {
            // A day that has not come was counted while the clock was wrong.
            let today = sent.wall.as_millis() / DAY_MS;
            match self.days.last_key_value() {
                Some((last, _)) if *last > today => self.days.pop_last(),
                _ => self.days.pop_first(),
            };
        }
        let open = self.interruptions.back_mut();
        let open = open.filter(|last| last.end == End::Open);
        match (open, outcome.result.as_ref().err()) {
            (None, None) => None,
            (Some(open), trouble) => {
                open.lasted = sent.uptime.since(self.began);
                if trouble.is_none() {
                    open.end = End::Over;
                    return Some(open.clone());
                }
                None
            }
            (None, Some(trouble)) => {
                self.began = sent.uptime;
                if self.interruptions.len() == INTERRUPTIONS {
                    self.interruptions.pop_front();
                }
                let begun = Interruption {
                    from: sent.wall,
                    lasted: Duration::ZERO,
                    end: End::Open,
                    trouble: *trouble,
                };
                self.interruptions.push_back(begun.clone());
                Some(begun)
            }
        }
    }

    /// Nobody has measured for a while, so what was open then has no end that anybody knows.
    pub(crate) fn lose_sight(&mut self) {
        if let Some(last) = self.interruptions.back_mut()
            && last.end == End::Open
        {
            last.end = End::Unseen;
        }
    }

    /// The file that [`Self::read`] reads.
    pub fn write(&self) -> String {
        let mut text =
            String::from("# Written by caudalis-probe, which reads it when it starts.\n");
        for (day, counted) in &self.days {
            let Day { probes, failed, .. } = counted;
            let _ = write!(text, "day {day} {probes} {failed}");
            for (site, count) in &counted.ways {
                let site = site.as_str().replace('\\', "\\\\").replace('"', "\\\"");
                let _ = write!(text, " \"{site}\" {count}");
            }
            text.push('\n');
        }
        for one in &self.interruptions {
            let (from, lasted) = (one.from.as_millis(), one.lasted.as_millis());
            let end = match one.end {
                End::Over => "over",
                End::Open => "open",
                End::Unseen => "unseen",
            };
            let trouble = Trouble::NAMES
                .iter()
                .find(|(known, _)| *known == one.trouble);
            let trouble = trouble.map_or("", |(_, name)| name);
            let _ = writeln!(text, "interruption {from} {lasted} {end} {trouble}");
        }
        text
    }

    /// The report as it was last saved. Whoever goes on with it has to
    /// [`lose_sight`](Self::lose_sight) of what was open then.
    pub fn read(text: &str) -> Result<Self, BadSettings> {
        let mut report = Self::default();
        for line in read_settings(text)? {
            match line.key() {
                "day" => {
                    let ([day, probes, failed], ways) = line.first()?;
                    let mut counted = Day {
                        probes: line.parse(probes)?,
                        failed: line.parse(failed)?,
                        ways: BTreeMap::new(),
                    };
                    for way in ways.chunks(2) {
                        let [site, count] = way else {
                            return Err(line.wrong("a site without a number"));
                        };
                        counted.ways.insert(SiteId::new(site), line.parse(count)?);
                    }
                    report.days.insert(line.parse(day)?, counted);
                }
                "interruption" => report.interruptions.push_back(interruption(&line)?),
                _ => return Err(line.wrong("there is no such thing in a report")),
            }
        }
        Ok(report)
    }

    /// For people. `now` tells which days are the last ones.
    pub fn text(&self, site: &SiteId, now: Timestamp) -> String {
        let sites: BTreeSet<_> = self.days.values().flat_map(|day| day.ways.keys()).collect();
        let mut text = format!(
            "Availability as measured at site {site}: one command a second to the canary. It is\n\
             available if the canary has carried it out within 900 ms, through either site.\n\n\
             {:<15}{:>10}{:>9}{:>13}",
            "UTC day", "probes", "failed", "available"
        );
        for site in &sites {
            let _ = write!(text, "{:>16}", format!("through {site}"));
        }
        text.push('\n');
        let mut row = |name: &str, day: &Day| {
            let share = |count| percent(count, day.probes);
            let available = share(day.probes.saturating_sub(day.failed));
            let (probes, failed) = (day.probes, day.failed);
            let _ = write!(text, "{name:<15}{probes:>10}{failed:>9}{available:>13}");
            for site in &sites {
                let _ = write!(
                    text,
                    "{:>16}",
                    share(day.ways.get(*site).copied().unwrap_or(0))
                );
            }
            text.push('\n');
        };
        let today = now.as_millis() / DAY_MS;
        for (name, days) in [("last 30 days", 30), ("last 400 days", 400)] {
            let mut sum = Day::default();
            let last = |day: u64| day <= today && day.saturating_add(days) > today;
            let within = self.days.iter().filter(|(day, _)| last(**day));
            within.for_each(|(_, day)| sum.add(day));
            row(name, &sum);
        }
        for (day, counted) in self.days.iter().rev() {
            row(&date(*day), counted);
        }
        text += "\nInterruptions, latest first\n";
        if self.interruptions.is_empty() {
            text += "none\n";
        }
        for one in self.interruptions.iter().rev() {
            let (from, trouble) = (utc(one.from.as_millis()), one.trouble);
            let lasted = one.lasted.as_secs_f64();
            let end = match one.end {
                End::Open => ", and goes on",
                End::Over => "",
                End::Unseen => " or longer: the probe stopped",
            };
            let _ = writeln!(text, "{from}  {lasted:.1} s{end}  ({trouble})");
        }
        text
    }
}

fn interruption(line: &Line) -> Result<Interruption, BadSettings> {
    let [from, lasted, end, trouble] = line.exactly()?;
    let known = Trouble::NAMES.iter().find(|(_, name)| *name == trouble);
    Ok(Interruption {
        from: Timestamp::from_millis(line.parse(from)?),
        lasted: Duration::from_millis(line.parse(lasted)?),
        end: match end {
            "open" => End::Open,
            "over" => End::Over,
            "unseen" => End::Unseen,
            _ => return Err(line.wrong("no such end")),
        },
        trouble: known.ok_or_else(|| line.wrong("no such trouble"))?.0,
    })
}

/// Rounded down, so that 100 % means that nothing was missed.
fn percent(count: u64, of: u64) -> String {
    let share = (u128::from(count) * 10_000_000).checked_div(of.into());
    share.map_or_else(
        || "-".to_owned(),
        |share| format!("{}.{:05} %", share / 100_000, share % 100_000),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// 2026-12-31 23:59:50 UTC.
    const EVENING: u64 = 1_798_761_590_000;

    fn outcome(result: Result<&[&str], Trouble>) -> Outcome {
        let sites = |sites: &[&str]| sites.iter().map(|site| SiteId::new(*site)).collect();
        Outcome {
            result: result.map(sites),
            details: String::new(),
        }
    }

    /// Clocks for a probe `second` seconds after the evening began.
    fn at(second: u64) -> Now {
        Now {
            uptime: Uptime::from_millis(5_000 + second * 1_000),
            wall: Timestamp::from_millis(EVENING + second * 1_000),
        }
    }

    /// AC4: over midnight and a restart.
    #[test]
    fn days_and_interruptions_are_right() {
        let mut report = Report::default();
        let (both, one) = (outcome(Ok(&["a", "b"])), outcome(Ok(&["b"])));
        let lost = outcome(Err(Trouble::NoControl));
        for second in 0..8 {
            assert_eq!(report.record(at(second), &both), None);
        }
        // Four of them fail, two on each side of midnight.
        let begun = report.record(at(8), &lost).unwrap();
        assert_eq!((begun.end, begun.lasted), (End::Open, Duration::ZERO));
        for second in 9..12 {
            let trouble = outcome(Err(Trouble::Canary));
            assert_eq!(report.record(at(second), &trouble), None);
        }
        let text = report.text(&"a".into(), at(11).wall);
        assert!(text.contains("3.0 s, and goes on"));
        let ended = report.record(at(12), &one).unwrap();
        let expected = Interruption {
            from: at(8).wall,
            lasted: Duration::from_secs(4),
            end: End::Over,
            // The reason of the first.
            trouble: Trouble::NoControl,
        };
        assert_eq!(ended, expected);
        assert_eq!(report.record(at(13), &both), None);

        let day = |probes, failed, a, b| Day {
            probes,
            failed,
            ways: [("a".into(), a), ("b".into(), b)].into(),
        };
        let days: Vec<_> = report.days().values().cloned().collect();
        assert_eq!(days, [day(10, 2, 8, 8), day(4, 2, 1, 2)]);

        // It fails, and the probe is restarted meanwhile.
        report.record(at(14), &lost);
        report.record(at(15), &lost);
        let mut report = Report::read(&report.write()).unwrap();
        assert_eq!(report.interruptions()[1].end, End::Open);
        report.lose_sight();
        let first = &report.interruptions()[1];
        assert_eq!(
            (first.end, first.lasted),
            (End::Unseen, Duration::from_secs(1))
        );
        // What nobody has seen is neither good nor bad.
        assert_eq!(report.record(at(600), &both), None);
        let days: Vec<_> = report.days().values().cloned().collect();
        assert_eq!(days, [day(10, 2, 8, 8), day(7, 4, 2, 3)]);

        let text = report.text(&"a".into(), at(600).wall);
        for line in [
            "UTC day            probes   failed    available       through a       through b",
            "last 30 days           17        6   64.70588 %      58.82352 %      64.70588 %",
            "2027-01-01              7        4   42.85714 %      28.57142 %      42.85714 %",
            "2026-12-31             10        2   80.00000 %      80.00000 %      80.00000 %",
            "2027-01-01 00:00:04.000Z  1.0 s or longer: the probe stopped  \
             (no node that answered was in control)",
            "2026-12-31 23:59:58.000Z  4.0 s  (no node that answered was in control)",
        ] {
            assert!(text.lines().any(|found| found == line), "{line}\n{text}");
        }
    }

    /// AC4: somebody sets the clock. The length does not change.
    #[test]
    fn a_length_is_measured_with_the_clock_that_nobody_sets() {
        let lost = outcome(Err(Trouble::NoNode));
        for wall in [0, EVENING / 2, 2 * EVENING] {
            let mut report = Report::default();
            report.record(at(0), &lost);
            let later = Now {
                wall: Timestamp::from_millis(wall),
                ..at(3)
            };
            let ended = report.record(later, &outcome(Ok(&["a"]))).unwrap();
            assert_eq!(ended.lasted, Duration::from_secs(3));
            assert_eq!(ended.from, at(0).wall);
        }
    }

    /// AC4: a probe that was counted under a day far ahead hides nothing.
    #[test]
    fn a_day_that_has_not_come_does_not_count() {
        let lost = outcome(Err(Trouble::NoNode));
        let mut report = Report::default();
        for day in 0..400 {
            let mut now = at(day * 2);
            now.wall = Timestamp::from_millis(EVENING + day * DAY_MS);
            report.record(now, &lost);
        }
        let last = Timestamp::from_millis(EVENING + 399 * DAY_MS);
        for ahead in 1..5 {
            let mut now = at(1_000 + ahead);
            now.wall = Timestamp::from_millis(EVENING + (1_000 + ahead) * DAY_MS);
            report.record(now, &outcome(Ok(&["a"])));
        }
        let now = Now {
            wall: last,
            ..at(1_010)
        };
        report.record(now, &lost);
        let text = report.text(&"a".into(), last);
        let row = |name: &str| {
            let line = text.lines().find(|line| line.starts_with(name)).unwrap();
            let numbers = line[name.len()..].split_whitespace();
            numbers.take(2).map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(row("last 30 days"), ["31", "31"]);
        // Only the day that was displaced while the clock was wrong is lost.
        assert_eq!(report.days().len(), 400);
        assert_eq!(row("last 400 days")[0], row("last 400 days")[1]);
        assert!(row("last 400 days")[0].parse::<u32>().unwrap() >= 397);
    }

    /// The probe or its machine was frozen in the middle.
    #[test]
    fn nobody_claims_to_have_seen_what_happened_in_a_gap() {
        let lost = outcome(Err(Trouble::NoNode));
        let mut report = Report::default();
        report.record(at(0), &lost);
        report.record(at(1), &lost);
        assert_eq!(report.record(at(100), &outcome(Ok(&["a"]))), None);
        report.record(at(101), &lost);
        assert!(report.record(at(150), &lost).is_some(), "another one");
        let ends: Vec<_> = report
            .interruptions()
            .iter()
            .map(|i| (i.end, i.lasted))
            .collect();
        let open = (End::Open, Duration::ZERO);
        let unseen = (End::Unseen, Duration::ZERO);
        assert_eq!(ends, [(End::Unseen, Duration::from_secs(1)), unseen, open]);
    }

    #[test]
    fn it_does_not_grow_for_ever() {
        let mut report = Report::default();
        for day in 0..3_000 {
            let mut now = at(day * 2);
            now.wall = Timestamp::from_millis(day * DAY_MS);
            let lost = Err(Trouble::Refused);
            report.record(now, &outcome(if day % 2 == 0 { lost } else { Ok(&[]) }));
        }
        assert_eq!(report.days().len(), 400);
        assert_eq!(*report.days().keys().next().unwrap(), 2_600);
        assert_eq!(report.interruptions().len(), 1_000);
        assert_eq!(report.interruptions()[0].from.as_millis(), 1_000 * DAY_MS);
        assert!(report.write().len() < 100_000);
    }

    #[test]
    fn a_hundred_percent_means_that_nothing_was_missed() {
        assert_eq!(percent(86_400, 86_400), "100.00000 %");
        assert_eq!(percent(99_999_999, 100_000_000), "99.99999 %");
        assert_eq!(percent(0, 5), "0.00000 %");
        assert_eq!(percent(0, 0), "-");
        assert_eq!(percent(u64::MAX, u64::MAX), "100.00000 %");
        let empty = Report::default().text(&"a".into(), at(0).wall);
        assert!(empty.contains("none"), "{empty}");
    }

    #[test]
    fn a_damaged_file_is_refused() {
        for wrong in [
            "day 1 2",
            "day 1 2 x",
            "day 1 2 3 a",
            "interruption 1 2 over",
            "interruption 1 2 maybe canary",
            "interruption 1 2 over nothing",
            "week 1",
        ] {
            assert!(Report::read(wrong).is_err(), "{wrong}");
        }
    }

    proptest! {
        /// AC4: whatever happens, the numbers fit together, and a restart changes only what was
        /// open.
        #[test]
        fn the_numbers_fit_together(
            steps in prop::collection::vec((0u64..20, 0u64..200_000, 0usize..6), 0..80),
            site in "\\PC*",
        ) {
            let mut report = Report::default();
            let (mut uptime, mut failed) = (0, 0);
            for (gap, wall, what) in &steps {
                uptime += gap * 1_000;
                let now = Now {
                    uptime: Uptime::from_millis(uptime),
                    wall: Timestamp::from_millis(wall * 10_000),
                };
                let result = match Trouble::NAMES.get(*what) {
                    Some((trouble, _)) => Err(*trouble),
                    None => Ok(&[site.as_str(), site.as_str()][..]),
                };
                failed += u64::from(result.is_err());
                report.record(now, &outcome(result));
                prop_assert_eq!(result.is_err(), report.interruptions().back()
                    .is_some_and(|last| last.end == End::Open));
            }
            let mut sum = Day::default();
            report.days().values().for_each(|day| sum.add(day));
            let good = steps.len() as u64 - failed;
            prop_assert_eq!((sum.probes, sum.failed), (steps.len() as u64, failed));
            prop_assert_eq!(sum.ways.values().sum::<u64>(), good);
            let _ = report.text(&"a".into(), at(0).wall);
            let read = Report::read(&report.write()).unwrap();
            prop_assert_eq!(&read.days, &report.days);
            prop_assert_eq!(&read.interruptions, &report.interruptions);
        }

        #[test]
        fn no_file_makes_it_panic(text in "((day|interruption)( [0-9]{1,20})*( \\PC*)?\n)*") {
            if let Ok(report) = Report::read(&text) {
                let _ = report.text(&"a".into(), at(0).wall);
            }
        }
    }
}
