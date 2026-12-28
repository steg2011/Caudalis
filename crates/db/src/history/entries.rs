//! What a row says.

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, Measurement, OutputValue, Shown, Slot, Telemetry};
use caudalis_proto::log::audit_entry::What;
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{AuditEntry, Event, LogRecord};
use caudalis_proto::{Bytes, EventId, Message, ROUND_MS, Timestamp};
use tokio_postgres::Row;

use super::unsigned;
use crate::DbError;

/// The end of the year 9999. Postgres knows later times, but nobody has a use for them.
const LAST_MOMENT: u64 = 253_402_300_799_000;
/// The beginning of 2026. No sign has been shown by this program before, so a clock that says so was
/// not set yet.
const FIRST_MOMENT: u64 = 1_767_225_600_000;
/// A clock that is further ahead than this is wrong (spec 012, A9).
const AHEAD_MS: u64 = 3_600_000;
/// And one that is further behind.
const BEHIND_MS: u64 = 400 * 86_400_000;

/// `None` if it is no time at all.
pub(super) fn moment(ms: u64) -> Option<i64> {
    let ms = (1..=LAST_MOMENT).contains(&ms).then_some(ms)?;
    i64::try_from(ms).ok()
}

/// Postgres stores any text except this one character.
pub(super) fn clean(text: &str) -> String {
    text.replace('\0', "\u{fffd}")
}

fn believable(at_ms: u64, now: Timestamp) -> bool {
    let now = now.as_millis();
    (now.saturating_sub(BEHIND_MS)..=now.saturating_add(AHEAD_MS)).contains(&at_ms)
}

/// An operator event as it is stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    /// Its name.
    pub id: EventId,
    /// When it happened.
    pub at_ms: u64,
    /// An encoded [`Event`].
    pub event: Bytes,
}

impl Logged {
    pub(super) fn read(row: &Row) -> Result<Self, DbError> {
        let (epoch, index) = (unsigned(row, 0)?, unsigned(row, 1)?);
        Ok(Self {
            id: EventId { epoch, index },
            at_ms: unsigned(row, 2)?,
            event: row.try_get::<_, Vec<u8>>(3)?.into(),
        })
    }
}

/// What is taken out of an event so that it can be searched for.
pub(super) struct EventColumns {
    pub id: EventId,
    pub at_ms: Option<i64>,
    pub node: String,
    pub operator: String,
    pub corridor: String,
    pub entity: String,
    pub kind: String,
}

impl EventColumns {
    pub fn new(record: &LogRecord) -> Self {
        // One that cannot be read is stored all the same.
        let event = Event::decode(record.event.clone()).unwrap_or_default();
        let kind = match &event.change {
            Some(Change::Deletion(_)) => "deletion",
            Some(Change::Incident(_)) => "incident",
            Some(Change::Plan(_)) => "plan",
            Some(Change::Override(_)) => "override",
            Some(Change::Placement(_)) => "placement",
            None => "",
        };
        Self {
            id: record.event_id(),
            at_ms: moment(event.at_ms),
            node: clean(&event.node),
            operator: clean(&event.operator),
            corridor: clean(&event.corridor),
            entity: clean(&event.entity_id),
            kind: kind.to_owned(),
        }
    }
}

pub(super) fn audit_kind(entry: &AuditEntry) -> &'static str {
    match &entry.what {
        Some(What::Started(_)) => "started",
        Some(What::ControlTaken(_)) => "control_taken",
        Some(What::ControlEnded(_)) => "control_ended",
        Some(What::HandoverAsked(_)) => "handover_asked",
        Some(What::Alarm(_)) => "alarm",
        Some(What::RoadTaken(_)) => "road_taken",
        None => "",
    }
}

/// What a sign showed from a moment on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    /// Who said so.
    pub field_processor: String,
    /// Names its start.
    pub boot: u64,
    /// Counts from that start.
    pub index: u64,
    /// When.
    pub at_ms: u64,
    /// The clock of the field processor was right. If not, `at_ms` is when the node heard of it.
    pub clock_right: bool,
    /// The sign.
    pub device: String,
    /// What it showed, for people. `None` if nobody knew.
    pub value: Option<String>,
    /// It was dark or did not answer.
    pub faulty: bool,
    /// What decided it, or empty.
    pub slot: String,
    /// The plan, if it was one.
    pub plan: String,
    /// The epoch of the last command that the sign had accepted.
    pub epoch: u64,
    /// The sequence number of that command.
    pub sequence: u64,
}

impl Display {
    /// What a field processor has just said in this message.
    pub fn new(telemetry: &Telemetry, shown: &Shown, now: Timestamp) -> Self {
        let clock_right = match telemetry.sent_at_ms {
            // A release that does not say what its clock is at.
            0 => believable(shown.at_ms, now),
            // A sign may have shown the same for years.
            sent => believable(sent, now) && (FIRST_MOMENT..=sent).contains(&shown.at_ms),
        };
        let slot = match shown.slot() {
            Slot::Unspecified => "",
            Slot::LocalMaintenance => "local maintenance",
            Slot::Operator => "operator",
            Slot::ResponsePlan => "plan",
            Slot::Algorithm => "algorithm",
            Slot::LocalFallback => "local fallback",
        };
        Self {
            field_processor: telemetry.field_processor_id.clone(),
            boot: telemetry.boot,
            index: shown.index,
            at_ms: if clock_right {
                shown.at_ms
            } else {
                now.as_millis()
            },
            clock_right,
            device: shown.device_id.clone(),
            value: shown.output.as_ref().and_then(in_words),
            faulty: shown.faulty,
            slot: slot.to_owned(),
            plan: shown.plan_id.clone(),
            epoch: shown.epoch,
            sequence: shown.sequence,
        }
    }

    pub(super) fn read(row: &Row) -> Result<Self, DbError> {
        Ok(Self {
            field_processor: row.try_get(0)?,
            boot: unsigned(row, 1)?,
            index: unsigned(row, 2)?,
            at_ms: unsigned(row, 3)?,
            clock_right: row.try_get(4)?,
            device: row.try_get(5)?,
            value: row.try_get(6)?,
            faulty: row.try_get(7)?,
            slot: row.try_get(8)?,
            plan: row.try_get(9)?,
            epoch: unsigned(row, 10)?,
            sequence: unsigned(row, 11)?,
        })
    }
}

/// A value for people. `None` if this release does not know it.
pub fn in_words(output: &OutputValue) -> Option<String> {
    Some(match output.value.as_ref()? {
        Value::SpeedKmh(kmh) => format!("speed {kmh}"),
        Value::Lane(lane) => match LaneState::try_from(*lane).ok()? {
            LaneState::Unspecified => return None,
            lane => {
                let name = lane.as_str_name().trim_start_matches("LANE_STATE_");
                format!("lane {}", name.to_lowercase().replace('_', " "))
            }
        },
        Value::Text(text) => format!("text {text:?}"),
        Value::Blank(_) => "blank".to_owned(),
    })
}

/// One round at one detector station.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Station {
    /// The station.
    pub station: String,
    /// When the round began.
    pub at_ms: u64,
    /// How many vehicles passed.
    pub vehicles: u32,
    /// Their mean speed.
    pub speed_kmh: u32,
    /// How much of the time a vehicle stood over the detector, in thousandths.
    pub occupancy_permille: u32,
}

impl Station {
    /// What a field processor has just said. `None` if its clock is wrong, because then nobody
    /// can tell which round it was.
    pub fn new(measured: &Measurement, now: Timestamp) -> Option<Self> {
        let at_ms = measured.round.checked_mul(ROUND_MS)?;
        believable(at_ms, now).then(|| Self {
            station: measured.station_id.clone(),
            at_ms,
            vehicles: measured.vehicles,
            speed_kmh: measured.speed_kmh,
            occupancy_permille: measured.occupancy_permille,
        })
    }

    pub(super) fn read(row: &Row) -> Result<Self, DbError> {
        // They were 32 bits long when they were written.
        let number = |column| Ok::<_, DbError>(unsigned(row, column)? as u32);
        Ok(Self {
            station: row.try_get(0)?,
            at_ms: unsigned(row, 1)?,
            vehicles: number(2)?,
            speed_kmh: number(3)?,
            occupancy_permille: number(4)?,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    /// A9.
    #[test]
    fn a_wrong_clock_is_noticed() {
        let now = Timestamp::from_millis(NOW);
        let shown = |at_ms| {
            let shown = Shown {
                at_ms,
                ..Shown::default()
            };
            let display = Display::new(&Telemetry::default(), &shown, now);
            (display.at_ms, display.clock_right)
        };
        assert_eq!(shown(NOW - 60_000), (NOW - 60_000, true));
        assert_eq!(shown(NOW + 60_000), (NOW + 60_000, true));
        for wrong in [0, 5, NOW + 3_600_001, u64::MAX] {
            assert_eq!(shown(wrong), (NOW, false));
        }
        // The field processor says what its clock is at.
        let sent = |at_ms, sent_at_ms| {
            let shown = Shown {
                at_ms,
                ..Shown::default()
            };
            let telemetry = Telemetry {
                sent_at_ms,
                ..Telemetry::default()
            };
            let display = Display::new(&telemetry, &shown, now);
            (display.at_ms, display.clock_right)
        };
        let long_ago = NOW - 370 * 86_400_000;
        let longer = NOW - 379 * 86_400_000;
        assert_eq!(sent(long_ago, NOW), (long_ago, true));
        // Whenever it is told again, it is the same entry.
        let later = Display::new(
            &Telemetry {
                sent_at_ms: NOW * 2,
                ..Telemetry::default()
            },
            &Shown {
                at_ms: longer,
                ..Shown::default()
            },
            Timestamp::from_millis(NOW * 2),
        );
        assert_eq!((later.at_ms, later.clock_right), (longer, true));
        for (at_ms, sent_at_ms) in [(5, NOW), (5, 60_000), (NOW + 1, NOW), (NOW, NOW * 2)] {
            assert_eq!(sent(at_ms, sent_at_ms), (NOW, false));
        }
        let round = |round| {
            let measured = Measurement {
                round,
                ..Measurement::default()
            };
            Station::new(&measured, now).map(|station| station.at_ms)
        };
        assert_eq!(round(NOW / ROUND_MS), Some(NOW));
        for wrong in [0, NOW / ROUND_MS + 361, u64::MAX] {
            assert_eq!(round(wrong), None);
        }
    }

    #[test]
    fn values_are_told_in_words() {
        for (value, words) in [
            (Value::SpeedKmh(60), Some("speed 60")),
            (Value::Lane(LaneState::Closed.into()), Some("lane closed")),
            (Value::Lane(99), None),
            (Value::Blank(caudalis_proto::field::Blank {}), Some("blank")),
            (Value::Text("A\nB".into()), Some("text \"A\\nB\"")),
        ] {
            assert_eq!(in_words(&value.into()).as_deref(), words);
        }
        assert_eq!(in_words(&OutputValue::default()), None);
    }
}
