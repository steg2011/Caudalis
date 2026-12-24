use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use caudalis_host::{Tls, TlsError};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::task::JoinHandle;
use tokio_postgres::config::{LoadBalanceHosts, SslMode};
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use tokio_postgres::{Client, Config, NoTls, Socket};
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::{InvalidDnsNameError, ServerName};
use tokio_rustls::{Connect, TlsConnector, client};

use crate::{History, NotNow, Session, within};

/// How long one server may take before the next is asked.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Taken while the schema changes, so that two people do not do it at once.
const MIGRATION_LOCK: i64 = 0x6361_7564_616c_6973;

/// The database did not do what was asked.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// It answered with an error, or the connection broke.
    #[error("{}", with_source(.0))]
    Postgres(#[from] tokio_postgres::Error),
    /// The files with the certificates cannot be used.
    #[error(transparent)]
    Tls(#[from] TlsError),
    /// It did not answer in time.
    #[error("the database does not answer")]
    Silent,
    /// The schema is of a newer release.
    #[error("the database was changed by a newer release")]
    Newer,
    /// There is no such version.
    #[error("there is no version {0}")]
    NoVersion(u64),
    /// Something in the history is of a newer release, or damaged.
    #[error("an entry cannot be read by this release")]
    Unreadable,
    /// The step is not in order.
    #[error(transparent)]
    NotNow(#[from] NotNow),
}

impl DbError {
    /// The database works, but it does not take what it was given.
    pub fn is_about_content(&self) -> bool {
        let Self::Postgres(error) = self else {
            return false;
        };
        // Data exceptions, broken constraints and exceeded limits.
        let class = error.code().and_then(|code| code.code().get(..2));
        matches!(class, Some("22" | "23" | "54"))
    }
}

/// The client says only "db error" by itself.
fn with_source(error: &tokio_postgres::Error) -> String {
    match std::error::Error::source(error) {
        Some(source) => format!("{error}: {source}"),
        None => error.to_string(),
    }
}

/// Where the database is.
#[derive(Clone, Debug)]
pub struct Database {
    config: Config,
    tls: Option<Tls>,
}

impl Database {
    /// `settings` are those of any Postgres client, such as
    /// `host=db1,db2 user=caudalis_node dbname=caudalis`. A server that answers is used,
    /// and which one is left to chance.
    pub fn new(settings: &str, tls: Option<Tls>) -> Result<Self, DbError> {
        let mut config: Config = settings.parse()?;
        config.connect_timeout(CONNECT_TIMEOUT);
        // One that accepts and then hangs uses up all our patience. Then the next attempt must
        // not begin with it again.
        config.load_balance_hosts(LoadBalanceHosts::Random);
        // Never the default, which goes on without TLS if the server has none.
        config.ssl_mode(match tls {
            Some(_) => SslMode::Require,
            None => SslMode::Disable,
        });
        Ok(Self { config, tls })
    }

    /// Connects to the versions of the configuration.
    pub async fn connect(&self) -> Result<Session, DbError> {
        Ok(Session(self.open().await?))
    }

    /// Connects to the history of a site.
    pub async fn history(&self) -> Result<History, DbError> {
        History::new(self.open().await?).await
    }

    /// Reads the certificates anew.
    async fn open(&self) -> Result<Connection, DbError> {
        match &self.tls {
            Some(tls) => {
                let connector = Connector(Arc::new(tls.client()?));
                let (client, connection) = within(self.config.connect(connector)).await?;
                let task = tokio::spawn(async move { _ = connection.await });
                Ok(Connection { client, task })
            }
            None => {
                let (client, connection) = within(self.config.connect(NoTls)).await?;
                let task = tokio::spawn(async move { _ = connection.await });
                Ok(Connection { client, task })
            }
        }
    }
}

/// An open connection.
pub(crate) struct Connection {
    pub client: Client,
    task: JoinHandle<()>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Connection {
    /// Makes the changes to the schema that are not there yet, and returns how many those were.
    pub async fn migrate(&mut self, changes: &[&str]) -> Result<usize, DbError> {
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
        if done > changes.len() {
            return Err(DbError::Newer);
        }
        for (index, change) in changes.iter().enumerate().skip(done) {
            within(transaction.batch_execute(change)).await?;
            let note = "INSERT INTO schema_change (number) VALUES ($1)";
            within(transaction.execute(note, &[&(index as i64 + 1)])).await?;
        }
        within(transaction.commit()).await?;
        Ok(changes.len() - done)
    }
}

/// Lets the Postgres client use our TLS.
#[derive(Clone)]
struct Connector(Arc<ClientConfig>);

impl MakeTlsConnect<Socket> for Connector {
    type Stream = Encrypted;
    type TlsConnect = ConnectTo;
    type Error = InvalidDnsNameError;

    fn make_tls_connect(&mut self, host: &str) -> Result<ConnectTo, InvalidDnsNameError> {
        let name = ServerName::try_from(host.to_owned())?;
        Ok(ConnectTo(self.0.clone().into(), name))
    }
}

struct ConnectTo(TlsConnector, ServerName<'static>);

impl TlsConnect<Socket> for ConnectTo {
    type Stream = Encrypted;
    type Error = io::Error;
    type Future = Connecting;

    fn connect(self, stream: Socket) -> Connecting {
        Connecting(self.0.connect(self.1, stream))
    }
}

struct Connecting(Connect<Socket>);

impl Future for Connecting {
    type Output = io::Result<Encrypted>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0)
            .poll(cx)
            .map(|stream| stream.map(|stream| Encrypted(Box::new(stream))))
    }
}

struct Encrypted(Box<client::TlsStream<Socket>>);

impl TlsStream for Encrypted {
    /// Only passwords need one, and with TLS both sides have proved who they are.
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}

impl AsyncRead for Encrypted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Encrypted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}
