//! The history of one site (spec 012). Whatever is there already is not added again, so every
//! node of the site can write everything it knows.

mod entries;
mod merge;

pub use entries::{Display, Logged, Station, in_words};
pub use merge::{Entry, Merged, merge};

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::time::Duration;

use caudalis_proto::log::{AuditEntry, LogRecord};
use caudalis_proto::{Bytes, Message, Timestamp};
use entries::{EventColumns, audit_kind, clean, moment};
use tokio_postgres::Row;
use tokio_postgres::types::ToSql;

use crate::connect::Connection;
use crate::{DbError, within};

/// The changes of the schema, oldest first. One that has been released never changes.
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/history/0001_history.sql")];
/// How many entries one question may bring.
pub const LARGEST_ANSWER: i64 = 100_000;

/// A connection to the history of one site.
pub struct History(Connection);

type Values<'a> = [&'a (dyn ToSql + Sync)];

impl History {
    pub(crate) async fn new(connection: Connection) -> Result<Self, DbError> {
        // What people write as a time has none otherwise.
        within(connection.client.batch_execute("SET TimeZone TO 'UTC'")).await?;
        Ok(Self(connection))
    }

    /// Brings the schema up to date. Returns how many changes that took.
    pub async fn migrate(&mut self) -> Result<usize, DbError> {
        self.0.migrate(&MIGRATIONS).await
    }

    /// Deletes measurements when they are this old, from now on.
    pub async fn keep(&mut self, days: u32) -> Result<(), DbError> {
        let transaction = within(self.0.client.transaction()).await?;
        let remove = "SELECT remove_retention_policy('measurement', if_exists => true)";
        within(transaction.batch_execute(remove)).await?;
        let days = i32::try_from(days).unwrap_or(i32::MAX);
        let add = "SELECT add_retention_policy('measurement', make_interval(days => $1))";
        within(transaction.query(add, &[&days])).await?;
        within(transaction.commit()).await
    }

    /// The last operator event of each epoch. There are no gaps before it.
    pub async fn extent(&self) -> Result<BTreeMap<u64, u64>, DbError> {
        let last = "SELECT epoch, max(index) FROM operator_event GROUP BY epoch";
        let rows = within(self.0.client.query(last, &[])).await?;
        let read = |row: &Row| Ok((unsigned(row, 0)?, unsigned(row, 1)?));
        rows.iter().map(read).collect()
    }

    /// Fails if the database does not answer.
    pub async fn answers(&self) -> Result<(), DbError> {
        within(self.0.client.batch_execute("SELECT")).await
    }

    /// Adds operator events, all or none. They must follow what is there without a gap.
    pub async fn add_events(&self, records: &[LogRecord]) -> Result<(), DbError> {
        let columns: Vec<_> = records.iter().map(EventColumns::new).collect();
        let epoch: Vec<_> = columns.iter().map(|c| c.id.epoch as i64).collect();
        let index: Vec<_> = columns.iter().map(|c| c.id.index as i64).collect();
        let at: Vec<_> = columns.iter().map(|c| c.at_ms).collect();
        let text = |what: fn(&EventColumns) -> &String| -> Vec<_> {
            columns.iter().map(|c| what(c).as_str()).collect()
        };
        let event: Vec<&[u8]> = records.iter().map(|record| &record.event[..]).collect();
        let add = "INSERT INTO operator_event
                (epoch, index, at, node, operator, corridor, entity, kind, event)
            SELECT epoch, index, coalesce(to_timestamp(at / 1000.0), now()), node, operator,
                corridor, entity, kind, event
            FROM unnest($1::bigint[], $2::bigint[], $3::bigint[], $4::text[], $5::text[],
                $6::text[], $7::text[], $8::text[], $9::bytea[])
                AS new (epoch, index, at, node, operator, corridor, entity, kind, event)
            ORDER BY epoch, index
            ON CONFLICT DO NOTHING";
        let values: &Values = &[
            &epoch,
            &index,
            &at,
            &text(|c| &c.node),
            &text(|c| &c.operator),
            &text(|c| &c.corridor),
            &text(|c| &c.entity),
            &text(|c| &c.kind),
            &event,
        ];
        self.add(add, values).await
    }

    /// Adds audit entries, all or none.
    pub async fn add_audit(&self, entries: &[AuditEntry]) -> Result<(), DbError> {
        let node: Vec<_> = entries.iter().map(|e| clean(&e.node)).collect();
        let start: Vec<_> = entries.iter().map(|e| e.start as i64).collect();
        let index: Vec<_> = entries.iter().map(|e| e.index as i64).collect();
        let at: Vec<_> = entries.iter().map(|e| moment(e.at_ms)).collect();
        let kind: Vec<_> = entries.iter().map(audit_kind).collect();
        let entry: Vec<_> = entries.iter().map(Message::encode_to_vec).collect();
        let add = "INSERT INTO audit_entry (node, start, index, at, kind, entry)
            SELECT node, start, index, coalesce(to_timestamp(at / 1000.0), now()), kind, entry
            FROM unnest($1::text[], $2::bigint[], $3::bigint[], $4::bigint[], $5::text[],
                $6::bytea[]) AS new (node, start, index, at, kind, entry)
            ORDER BY node, start, index
            ON CONFLICT DO NOTHING";
        self.add(add, &[&node, &start, &index, &at, &kind, &entry])
            .await
    }

    /// Adds what signs showed, all or none.
    pub async fn add_displays(&self, displays: &[Display]) -> Result<(), DbError> {
        let number = |what: fn(&Display) -> u64| -> Vec<_> {
            displays.iter().map(|d| what(d) as i64).collect()
        };
        let text = |what: fn(&Display) -> &String| -> Vec<_> {
            displays.iter().map(|d| clean(what(d))).collect()
        };
        let clock_right: Vec<_> = displays.iter().map(|d| d.clock_right).collect();
        let faulty: Vec<_> = displays.iter().map(|d| d.faulty).collect();
        let value: Vec<_> = displays
            .iter()
            .map(|d| d.value.as_deref().map(clean))
            .collect();
        // In one order everywhere, so that two nodes never wait for each other.
        let add = "INSERT INTO sign_display (field_processor, boot, index, at, clock_right, device,
                value, faulty, slot, plan, epoch, sequence)
            SELECT field_processor, boot, index, to_timestamp(at / 1000.0), clock_right, device,
                value, faulty, slot, plan, epoch, sequence
            FROM unnest($1::text[], $2::bigint[], $3::bigint[], $4::bigint[], $5::boolean[],
                $6::text[], $7::text[], $8::boolean[], $9::text[], $10::text[], $11::bigint[],
                $12::bigint[])
                AS new (field_processor, boot, index, at, clock_right, device, value, faulty,
                    slot, plan, epoch, sequence)
            ORDER BY field_processor, boot, index
            ON CONFLICT DO NOTHING";
        let values: &Values = &[
            &text(|d| &d.field_processor),
            &number(|d| d.boot),
            &number(|d| d.index),
            &number(|d| d.at_ms),
            &clock_right,
            &text(|d| &d.device),
            &value,
            &faulty,
            &text(|d| &d.slot),
            &text(|d| &d.plan),
            &number(|d| d.epoch),
            &number(|d| d.sequence),
        ];
        self.add(add, values).await
    }

    /// Adds measurements, all or none.
    pub async fn add_measurements(&self, measured: &[Station]) -> Result<(), DbError> {
        let number = |what: fn(&Station) -> u64| -> Vec<_> {
            measured.iter().map(|m| what(m) as i64).collect()
        };
        let station: Vec<_> = measured.iter().map(|m| clean(&m.station)).collect();
        let add = "INSERT INTO measurement
                (station, at, vehicles, speed_kmh, occupancy_permille)
            SELECT station, to_timestamp(at / 1000.0), vehicles, speed_kmh, occupancy_permille
            FROM unnest($1::text[], $2::bigint[], $3::bigint[], $4::bigint[], $5::bigint[])
                AS new (station, at, vehicles, speed_kmh, occupancy_permille)
            ORDER BY station, at
            ON CONFLICT DO NOTHING";
        let values: &Values = &[
            &station,
            &number(|m| m.at_ms),
            &number(|m| m.vehicles.into()),
            &number(|m| m.speed_kmh.into()),
            &number(|m| m.occupancy_permille.into()),
        ];
        self.add(add, values).await
    }

    async fn add(&self, statement: &str, values: &Values<'_>) -> Result<(), DbError> {
        within(self.0.client.execute(statement, values)).await?;
        Ok(())
    }

    /// What Postgres takes this text for, such as `2026-12-24 17:30` or `yesterday`.
    pub async fn moment(&self, text: &str) -> Result<Timestamp, DbError> {
        let ask = "SELECT (extract(epoch FROM $1::text::timestamptz) * 1000)::bigint";
        let row = within(self.0.client.query_one(ask, &[&text])).await?;
        Ok(Timestamp::from_millis(unsigned(&row, 0)?))
    }

    /// The operator events of this time, oldest first.
    pub async fn events(&self, time: &Range<Timestamp>) -> Result<Vec<Logged>, DbError> {
        let ask = "SELECT epoch, index, (extract(epoch FROM at) * 1000)::bigint, event
            FROM operator_event WHERE at >= to_timestamp($1::bigint / 1000.0)
                AND at < to_timestamp($2::bigint / 1000.0)
            ORDER BY at, epoch, index LIMIT $3";
        let rows = self.ask(ask, time, None).await?;
        rows.iter().map(Logged::read).collect()
    }

    /// The audit entries of this time, oldest first.
    pub async fn audit(&self, time: &Range<Timestamp>) -> Result<Vec<AuditEntry>, DbError> {
        let ask = "SELECT entry
            FROM audit_entry WHERE at >= to_timestamp($1::bigint / 1000.0)
                AND at < to_timestamp($2::bigint / 1000.0)
            ORDER BY at, node, start, index LIMIT $3";
        let rows = self.ask(ask, time, None).await?;
        rows.iter().map(audit_entry).collect()
    }

    /// The latest starts and takeovers of the last 400 days, oldest first.
    pub async fn takeovers(&self, now: Timestamp) -> Result<Vec<AuditEntry>, DbError> {
        const DAY: Duration = Duration::from_secs(86_400);
        let ask = "SELECT entry
            FROM audit_entry WHERE at >= to_timestamp($1::bigint / 1000.0)
                AND at < to_timestamp($2::bigint / 1000.0)
                AND kind IN ('started', 'control_taken')
            ORDER BY at DESC, node DESC, start DESC, index DESC LIMIT $3";
        let rows = self.ask(ask, &(now - DAY * 400..now + DAY), None).await?;
        rows.iter().rev().map(audit_entry).collect()
    }

    /// What a sign showed in this time, and first of all what it showed when that began.
    pub async fn displays(
        &self,
        device: &str,
        time: &Range<Timestamp>,
    ) -> Result<Vec<Display>, DbError> {
        const COLUMNS: &str = "field_processor, boot, index,
            (extract(epoch FROM at) * 1000)::bigint, clock_right, device, value, faulty, slot,
            plan, epoch, sequence";
        let ask = format!(
            "(SELECT {COLUMNS} FROM sign_display
                WHERE device = $4 AND at < to_timestamp($1::bigint / 1000.0)
                ORDER BY at DESC, index DESC LIMIT 1)
            UNION ALL
            (SELECT {COLUMNS} FROM sign_display
                WHERE device = $4 AND at >= to_timestamp($1::bigint / 1000.0)
                    AND at < to_timestamp($2::bigint / 1000.0)
                ORDER BY at, index LIMIT $3)"
        );
        let rows = self.ask(&ask, time, Some(device)).await?;
        rows.iter().map(Display::read).collect()
    }

    /// What a detector station counted in this time, oldest first.
    pub async fn measurements(
        &self,
        station: &str,
        time: &Range<Timestamp>,
    ) -> Result<Vec<Station>, DbError> {
        let ask = "SELECT station, (extract(epoch FROM at) * 1000)::bigint, vehicles, speed_kmh,
                occupancy_permille
            FROM measurement WHERE station = $4 AND at >= to_timestamp($1::bigint / 1000.0)
                AND at < to_timestamp($2::bigint / 1000.0)
            ORDER BY at LIMIT $3";
        let rows = self.ask(ask, time, Some(station)).await?;
        rows.iter().map(Station::read).collect()
    }

    async fn ask(
        &self,
        question: &str,
        time: &Range<Timestamp>,
        device: Option<&str>,
    ) -> Result<Vec<Row>, DbError> {
        let from = moment(time.start.as_millis()).unwrap_or_default();
        let until = moment(time.end.as_millis()).unwrap_or_default();
        let mut values: Vec<&(dyn ToSql + Sync)> = vec![&from, &until, &LARGEST_ANSWER];
        if let Some(device) = &device {
            values.push(device);
        }
        within(self.0.client.query(question, &values)).await
    }
}

fn audit_entry(row: &Row) -> Result<AuditEntry, DbError> {
    let entry: Vec<u8> = row.try_get(0)?;
    // Only this module writes here.
    AuditEntry::decode(Bytes::from(entry)).map_err(|_| DbError::Unreadable)
}

/// Numbers are stored as Postgres has them, with a sign.
fn unsigned(row: &Row, column: usize) -> Result<u64, DbError> {
    Ok(row.try_get::<_, i64>(column)? as u64)
}

/// The epochs of these records, for whoever wants to know what is in a batch.
pub fn extent_of(records: &[LogRecord]) -> BTreeMap<u64, u64> {
    let mut extent = BTreeMap::new();
    for id in records
        .iter()
        .map(LogRecord::event_id)
        .collect::<BTreeSet<_>>()
    {
        extent.insert(id.epoch, id.index);
    }
    extent
}
