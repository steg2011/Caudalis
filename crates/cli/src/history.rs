//! `caudalis history`: what happened, from the databases of both sites (spec 012, A2).

use std::fmt::Write;
use std::ops::Range;

use caudalis_db::{Display, Entry, History, LARGEST_ANSWER, Logged, Station, in_words, merge};
use caudalis_proto::log::audit_entry::What;
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{AuditEntry, Event};
use caudalis_proto::{Message, SiteId, Timestamp};

use crate::{Failure, Settings, USAGE};

/// The histories that can be read.
struct Sites {
    open: Vec<(SiteId, History)>,
    /// What the reader has to know about the others.
    notes: String,
}

pub async fn run(settings: &Settings, arguments: &[&str]) -> Result<String, Failure> {
    if settings.history.is_empty() {
        return Err("the settings name no history".into());
    }
    match arguments {
        ["migrate"] => {
            // Each says how it went, so that nobody has to guess after an error.
            each(settings, async |mut history| {
                let changes = history.migrate().await?;
                Ok(format!("{changes} changes made"))
            })
            .await
        }
        ["keep", days] => {
            let days: u32 = days.parse().ok().filter(|days| *days > 0).ok_or(USAGE)?;
            each(settings, async |mut history| {
                history.keep(days).await?;
                Ok(format!("measurements are kept for {days} days"))
            })
            .await
        }
        ["events", from, until] => {
            let mut sites = Sites::open(settings).await?;
            let time = sites.time(from, until).await?;
            let events = sites.read(async |site| site.events(&time).await).await;
            let audit = sites.read(async |site| site.audit(&time).await).await;
            let mut lines: Vec<_> = events.iter().map(|e| (e.at_ms, event_line(e))).collect();
            lines.extend(audit.iter().map(|e| (e.at_ms, audit_line(e))));
            // Those of one moment stay as they are.
            lines.sort_by_key(|(at_ms, _)| *at_ms);
            Ok(sites.report(lines))
        }
        ["sign", sign, from, until] => {
            let mut sites = Sites::open(settings).await?;
            let time = sites.time(from, until).await?;
            let shown = sites
                .read(async |site| site.displays(sign, &time).await)
                .await;
            Ok(sites.report(shown.iter().map(|d| (d.at_ms, display_line(d)))))
        }
        ["station", station, from, until] => {
            let mut sites = Sites::open(settings).await?;
            let time = sites.time(from, until).await?;
            let measured = sites.read(async |site| site.measurements(station, &time).await);
            let measured = measured.await;
            Ok(sites.report(measured.iter().map(|m| (m.at_ms, station_line(m)))))
        }
        _ => Err(USAGE.into()),
    }
}

/// Does something at every site. An error if it failed anywhere.
async fn each(
    settings: &Settings,
    act: impl AsyncFn(History) -> Result<String, Failure>,
) -> Result<String, Failure> {
    let (mut text, mut failed) = (String::new(), false);
    for (site, database) in &settings.history {
        let done = async { act(database.history().await?).await }.await;
        failed |= done.is_err();
        let done = done.unwrap_or_else(|error| format!("failed: {error}"));
        writeln!(text, "site {site}: {done}")?;
    }
    if failed {
        Err(text.trim_end().into())
    } else {
        Ok(text)
    }
}

impl Sites {
    async fn open(settings: &Settings) -> Result<Self, Failure> {
        let mut sites = Self {
            open: Vec::new(),
            notes: String::new(),
        };
        for (site, database) in &settings.history {
            match database.history().await {
                Ok(history) => sites.open.push((site.clone(), history)),
                Err(error) => sites.missing(site, &error),
            }
        }
        if sites.open.is_empty() {
            return Err(sites.notes.trim_end().into());
        }
        Ok(sites)
    }

    fn missing(&mut self, site: &SiteId, error: &dyn std::fmt::Display) {
        self.notes += &format!("The history of site {site} is missing here: {error}\n");
    }

    /// People may write a time in any way that Postgres knows. Without a zone it is UTC.
    async fn time(&self, from: &str, until: &str) -> Result<Range<Timestamp>, Failure> {
        let (_, history) = self.open.first().ok_or("no history")?;
        Ok(history.moment(from).await?..history.moment(until).await?)
    }

    /// Asks every site, and puts together what they say.
    async fn read<T: Entry>(
        &mut self,
        ask: impl AsyncFn(&History) -> Result<Vec<T>, caudalis_db::DbError>,
    ) -> Vec<T> {
        let mut found = Vec::new();
        let open = std::mem::take(&mut self.open);
        for (site, history) in open {
            match ask(&history).await {
                Ok(entries) => {
                    if entries.len() as i64 >= LARGEST_ANSWER {
                        self.notes +=
                            &format!("Site {site} has more than fits. Ask for less time.\n");
                    }
                    found.push(entries);
                    self.open.push((site, history));
                }
                Err(error) => self.missing(&site, &error),
            }
        }
        let merged = merge(found);
        if merged.contradictions > 0 {
            self.notes += &format!(
                "WARNING: the sites contradict each other in {} entries, which are all here. \
                 That should never happen.\n",
                merged.contradictions
            );
        }
        merged.entries
    }

    fn report(self, lines: impl IntoIterator<Item = (u64, String)>) -> String {
        let mut text = self.notes;
        for (at_ms, line) in lines {
            text += &format!("{}  {}\n", utc(at_ms), one_line(&line));
        }
        text
    }
}

/// Some of it is what somebody typed. Nobody must be able to add a line that way.
fn one_line(text: &str) -> String {
    let shown = |c: char| match c.is_control() {
        true => c.escape_default().collect(),
        false => c.to_string(),
    };
    text.chars().map(shown).collect()
}

fn event_line(logged: &Logged) -> String {
    let id = logged.id;
    let Ok(event) = Event::decode(logged.event.clone()) else {
        return format!("{id}  an event that this release cannot read");
    };
    let who = match event.operator.as_str() {
        "" => "nobody",
        operator => operator,
    };
    let entity = &event.entity_id;
    let what = match &event.change {
        None => format!("something about {entity} that this release does not know"),
        Some(Change::Deletion(deletion)) => format!("ended {entity}: {}", deletion.reason),
        Some(Change::Incident(incident)) => format!(
            "incident {}: {} at {} m, lanes {:?}",
            incident.incident_id,
            incident
                .kind()
                .as_str_name()
                .trim_start_matches("INCIDENT_KIND_")
                .to_lowercase(),
            incident.position_m,
            incident.blocked_lanes
        ),
        Some(Change::Plan(plan)) => {
            let signs = plan.signs.iter().map(|sign| {
                let value = sign.claim.as_ref().and_then(|claim| claim.value.as_ref());
                let value = value.and_then(in_words).unwrap_or_else(|| "?".to_owned());
                format!("{} {value}", sign.device_id)
            });
            let how = if plan.recovered {
                "found on the road"
            } else {
                "confirmed"
            };
            let signs: Vec<_> = signs.collect();
            format!(
                "plan {} {how} for incident {:?} with road {}: {}",
                plan.plan_id,
                plan.incident_id,
                plan.road_version,
                signs.join(", ")
            )
        }
        Some(Change::Override(set)) => {
            let value = set.value.as_ref().and_then(in_words);
            let value = value.unwrap_or_else(|| "?".to_owned());
            format!("{} set to {value}", set.device_id)
        }
    };
    format!(
        "{who}: {what}  (event {id}, corridor {}, node {})",
        event.corridor, event.node
    )
}

fn audit_line(entry: &AuditEntry) -> String {
    let what = match &entry.what {
        None => "something that this release does not know".to_owned(),
        Some(What::Started(started)) => format!(
            "started with release {} and road {}{}",
            started.release,
            started.road_version,
            if started.lab { ", in a lab" } else { "" }
        ),
        Some(What::ControlTaken(epoch)) => format!("took control in epoch {epoch}"),
        Some(What::ControlEnded(epoch)) => format!("ended control in epoch {epoch}"),
        Some(What::HandoverAsked(asked)) => {
            let done = match asked.refused.as_str() {
                "" => String::new(),
                why => format!(", refused: {why}"),
            };
            let (who, to) = (&asked.operator, &asked.to_site);
            format!("{who} asked for a handover to site {to}{done}")
        }
        Some(What::Alarm(alarm)) => {
            let mut about = alarm.devices.clone();
            about.extend((!alarm.plan_id.is_empty()).then(|| format!("plan {}", alarm.plan_id)));
            let about = match about.is_empty() {
                true => String::new(),
                false => format!(" ({})", about.join(", ")),
            };
            format!("alarm {}{about}: {}", alarm.kind, alarm.detail)
        }
        Some(What::RoadTaken(road)) => {
            let (version, assignment) = (road.version, road.assignment);
            format!("runs version {version} of the road, assignment {assignment}")
        }
    };
    format!("node {}: {what}", entry.node)
}

fn display_line(display: &Display) -> String {
    let mut line = display.value.clone().unwrap_or_else(|| "unknown".into());
    if display.faulty {
        line += ", faulty";
    }
    match (display.slot.as_str(), display.plan.as_str()) {
        ("", _) => {}
        (slot, "") => line += &format!(", by {slot}"),
        (slot, plan) => line += &format!(", by {slot} {plan}"),
    }
    if display.epoch > 0 {
        line += &format!(", last command {}.{}", display.epoch, display.sequence);
    }
    if !display.clock_right {
        line += " (its clock was wrong, so this is when a node heard of it)";
    }
    line
}

fn station_line(measured: &Station) -> String {
    let speed = match measured.vehicles {
        0 => "-".to_owned(),
        _ => format!("{} km/h", measured.speed_kmh),
    };
    let occupied = f64::from(measured.occupancy_permille) / 10.0;
    format!(
        "{} vehicles, {speed}, {occupied:.1} % occupied",
        measured.vehicles
    )
}

/// A moment as people write it, in UTC.
fn utc(at_ms: u64) -> String {
    let (day, ms) = (at_ms / 86_400_000, at_ms % 86_400_000);
    let (year, month, date) = civil(day);
    let (hour, minute) = (ms / 3_600_000, ms / 60_000 % 60);
    let (second, ms) = (ms / 1_000 % 60, ms % 1_000);
    format!("{year:04}-{month:02}-{date:02} {hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// The date that is this many days after 1970 began. Every 400 years have the same days.
fn civil(day: u64) -> (u64, u64, u64) {
    // Counted from March, a leap day is the last of its year.
    let day = day + 719_468;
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
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::EventId;
    use caudalis_proto::field::output_value::Value;
    use caudalis_proto::log::{AlarmRaised, Override};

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

    #[test]
    fn nobody_can_add_a_line() {
        let entry = AuditEntry {
            node: "a1".into(),
            what: Some(What::Alarm(AlarmRaised {
                detail: "\u{e9}\n2026-01-01 kim: s1 set to speed 30\r\u{1b}[2J".into(),
                ..AlarmRaised::default()
            })),
            ..AuditEntry::default()
        };
        let sites = Sites {
            open: Vec::new(),
            notes: String::new(),
        };
        let told = sites.report([(0, audit_line(&entry))]);
        assert_eq!(told.lines().count(), 1);
        assert!(told.contains("\u{e9}\\n2026"), "{told}");
        assert!(!told.trim_end().contains(char::is_control));
    }

    #[test]
    fn people_can_read_it() {
        let event = Event {
            entity_id: "override-s1".into(),
            corridor: "north".into(),
            node: "a1".into(),
            operator: "kim".into(),
            change: Some(Change::Override(Override {
                device_id: "s1".into(),
                value: Some(Value::SpeedKmh(60).into()),
            })),
            ..Event::default()
        };
        let mut logged = Logged {
            id: EventId { epoch: 4, index: 2 },
            at_ms: 0,
            event: event.encode_to_vec().into(),
        };
        let line = event_line(&logged);
        assert!(
            line.starts_with("kim: s1 set to speed 60  (event 4."),
            "{line}"
        );
        logged.event = vec![0xff].into();
        assert!(event_line(&logged).contains("cannot read"));
        let entry = AuditEntry {
            node: "a1".into(),
            what: Some(What::Alarm(AlarmRaised {
                kind: "sign_lost".into(),
                detail: "gone".into(),
                plan_id: "p".into(),
                devices: vec!["s1".into()],
            })),
            ..AuditEntry::default()
        };
        let line = audit_line(&entry);
        assert_eq!(line, "node a1: alarm sign_lost (s1, plan p): gone");
    }
}
