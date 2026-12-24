//! The databases: one with the versions of the configuration, and one for the history of each site
//! (ADR 0008, specs 011 and 012).
//!
//! Nothing in the control path needs them. A node reads which version its site is to run, and keeps
//! its own copy. It adds to the history of its site. Everything else is done with the program of
//! an administrator.

mod assignment;
mod connect;
mod history;

pub use assignment::{Assigned, Change, NotNow, Standing, finish, revert, stage};
pub use connect::{Database, DbError};
pub use history::{
    Display, Entry, History, LARGEST_ANSWER, Logged, Merged, Station, extent_of, in_words, merge,
};

use std::time::Duration;

use caudalis_proto::SiteId;
use tokio_postgres::{Client, Row, Transaction};

use crate::connect::Connection;

/// The changes of the schema, oldest first. One that has been released never changes.
///
/// Whatever a change takes away must be unused since the release before (CLAUDE.md).
const MIGRATIONS: [&str; 1] = [include_str!(
    "../migrations/configuration/0001_versions.sql"
)];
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

/// A connection to the database with the configuration.
pub struct Session(Connection);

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
        self.0.migrate(&MIGRATIONS).await
    }

    /// Adds a version of the road and returns its number. Whoever calls this has checked it.
    pub async fn add(&mut self, author: &str, note: &str, road: &str) -> Result<u64, DbError> {
        let transaction = within(self.0.client.transaction()).await?;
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
        let rows = within(self.0.client.query(all, &[])).await?;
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
        let row = within(self.0.client.query_opt(road, &[&number(version)?])).await?;
        let row = row.ok_or(DbError::NoVersion(version))?;
        Ok(row.try_get(0)?)
    }

    /// Which site is to run what.
    pub async fn standing(&self) -> Result<Standing, DbError> {
        read_standing(&self.0.client).await
    }

    /// Assigns what `change` makes of the present standing. Nobody can change it in between.
    pub async fn assign(
        &mut self,
        author: &str,
        change: impl FnOnce(&Standing) -> Result<Change, NotNow>,
    ) -> Result<Standing, DbError> {
        let transaction = within(self.0.client.transaction()).await?;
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
