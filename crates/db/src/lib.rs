//! The database with the versions of the configuration (ADR 0008, spec 011).
//!
//! Nothing in the control path needs it. A node reads which version its site is to run, and
//! keeps its own copy. Only the tool of an administrator writes.

mod assignment;
mod connect;

pub use assignment::{Assigned, Change, NotNow, Standing, finish, revert, stage};
pub use connect::{Database, DbError};

use std::time::Duration;

use caudalis_proto::SiteId;
use tokio::task::JoinHandle;
use tokio_postgres::{Client, Row, Transaction};

/// The changes of the schema, oldest first. One that has been released never changes.
///
/// Whatever a change takes away must be unused since the release before (CLAUDE.md).
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_configuration.sql")];
/// Taken while the schema changes, so that two people do not do it at once.
const MIGRATION_LOCK: i64 = 0x6361_7564_616c_6973;
/// How long the database may take for anything.
const PATIENCE: Duration = Duration::from_secs(10);

/// A version of the road, without its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// Its number. They count up from 1.
    pub number: u64,
    /// When it was added, as the database writes it.
    pub made_at: String,
    /// Who added it.
    pub author: String,
    /// What they said about it.
    pub note: String,
}

/// A connection to the database.
pub struct Session {
    client: Client,
    connection: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.connection.abort();
    }
}

async fn within<T>(
    asked: impl Future<Output = Result<T, tokio_postgres::Error>>,
) -> Result<T, DbError> {
    match tokio::time::timeout(PATIENCE, asked).await {
        Ok(answer) => Ok(answer?),
        Err(_) => Err(DbError::Silent),
    }
}

fn number(value: u64) -> Result<i64, DbError> {
    i64::try_from(value).map_err(|_| DbError::NoVersion(value))
}

impl Session {
    /// Brings the schema up to date. Returns how many changes that took.
    pub async fn migrate(&mut self) -> Result<usize, DbError> {
        // One transaction: all of them or none.
        let transaction = within(self.client.transaction()).await?;
        let lock = "SELECT pg_advisory_xact_lock($1)";
        within(transaction.execute(lock, &[&MIGRATION_LOCK])).await?;
        within(transaction.batch_execute(
            "CREATE TABLE IF NOT EXISTS schema_change (
                number bigint PRIMARY KEY,
                made_at timestamptz NOT NULL DEFAULT now()
            )",
        ))
        .await?;
        let done = "SELECT coalesce(max(number), 0) FROM schema_change";
        let done: i64 = within(transaction.query_one(done, &[])).await?.try_get(0)?;
        let done = usize::try_from(done).unwrap_or(usize::MAX);
        if done > MIGRATIONS.len() {
            return Err(DbError::Newer);
        }
        for (index, change) in MIGRATIONS.iter().enumerate().skip(done) {
            within(transaction.batch_execute(change)).await?;
            let note = "INSERT INTO schema_change (number) VALUES ($1)";
            within(transaction.execute(note, &[&(index as i64 + 1)])).await?;
        }
        within(transaction.commit()).await?;
        Ok(MIGRATIONS.len() - done)
    }

    /// Adds a version of the road and returns its number. Whoever calls this has checked it.
    pub async fn add(&mut self, author: &str, note: &str, road: &str) -> Result<u64, DbError> {
        let transaction = within(self.client.transaction()).await?;
        // Two people who add one at the same time wait for each other.
        let lock = "LOCK TABLE config_version IN SHARE ROW EXCLUSIVE MODE";
        within(transaction.batch_execute(lock)).await?;
        let add = "INSERT INTO config_version (number, author, note, road)
            SELECT coalesce(max(number), 0) + 1, $1, $2, $3 FROM config_version
            RETURNING number";
        let row = within(transaction.query_one(add, &[&author, &note, &road])).await?;
        let added: i64 = row.try_get(0)?;
        within(transaction.commit()).await?;
        Ok(added.unsigned_abs())
    }

    /// Every version, newest first. Number 0 stands for the file of the installation.
    pub async fn versions(&self) -> Result<Vec<Version>, DbError> {
        let all = "SELECT number, to_char(made_at, 'YYYY-MM-DD HH24:MI:SS TZ'), author, note
            FROM config_version ORDER BY number DESC";
        let rows = within(self.client.query(all, &[])).await?;
        let read = |row: &Row| {
            Ok(Version {
                number: row.try_get::<_, i64>(0)?.unsigned_abs(),
                made_at: row.try_get(1)?,
                author: row.try_get(2)?,
                note: row.try_get(3)?,
            })
        };
        rows.iter().map(read).collect()
    }

    /// The text of a version. That of version 0 is not here.
    pub async fn road(&self, version: u64) -> Result<String, DbError> {
        let road = "SELECT road FROM config_version WHERE number = $1";
        let row = within(self.client.query_opt(road, &[&number(version)?])).await?;
        let row = row.ok_or(DbError::NoVersion(version))?;
        Ok(row.try_get(0)?)
    }

    /// Which site is to run what.
    pub async fn standing(&self) -> Result<Standing, DbError> {
        read_standing(&self.client).await
    }

    /// Assigns what `change` makes of the present standing. Nobody can change it in between.
    pub async fn assign(
        &mut self,
        author: &str,
        change: impl FnOnce(&Standing) -> Result<Change, NotNow>,
    ) -> Result<Standing, DbError> {
        let transaction = within(self.client.transaction()).await?;
        let lock = "LOCK TABLE assignment IN SHARE ROW EXCLUSIVE MODE";
        within(transaction.batch_execute(lock)).await?;
        let standing = transaction_standing(&transaction).await?;
        for (site, version, previous) in change(&standing)? {
            let previous = previous.map(number).transpose()?;
            let add = "INSERT INTO assignment (site, version, previous, author)
                VALUES ($1, $2, $3, $4)";
            let values: [&(dyn tokio_postgres::types::ToSql + Sync); 4] =
                [&site.as_str(), &number(version)?, &previous, &author];
            within(transaction.execute(add, &values)).await?;
        }
        let standing = transaction_standing(&transaction).await?;
        within(transaction.commit()).await?;
        Ok(standing)
    }
}

const STANDING: &str = "SELECT DISTINCT ON (site) site, serial, version, previous
    FROM assignment ORDER BY site, serial DESC";

async fn read_standing(client: &Client) -> Result<Standing, DbError> {
    to_standing(&within(client.query(STANDING, &[])).await?)
}

async fn transaction_standing(transaction: &Transaction<'_>) -> Result<Standing, DbError> {
    to_standing(&within(transaction.query(STANDING, &[])).await?)
}

fn to_standing(rows: &[Row]) -> Result<Standing, DbError> {
    let read = |row: &Row| {
        let previous: Option<i64> = row.try_get(3)?;
        let assigned = Assigned {
            serial: row.try_get::<_, i64>(1)?.unsigned_abs(),
            version: row.try_get::<_, i64>(2)?.unsigned_abs(),
            previous: previous.map(i64::unsigned_abs),
        };
        Ok((SiteId::new(row.try_get::<_, &str>(0)?), assigned))
    };
    rows.iter().map(read).collect()
}
