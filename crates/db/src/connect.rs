use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use caudalis_host::{Tls, TlsError};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::config::{LoadBalanceHosts, SslMode};
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use tokio_postgres::{Config, NoTls, Socket};
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::{InvalidDnsNameError, ServerName};
use tokio_rustls::{Connect, TlsConnector, client};

use crate::{NotNow, Session, within};

/// How long one server may take before the next is asked.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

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
    /// The step is not in order.
    #[error(transparent)]
    NotNow(#[from] NotNow),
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

    /// Connects. Reads the certificates anew.
    pub async fn connect(&self) -> Result<Session, DbError> {
        match &self.tls {
            Some(tls) => {
                let connector = Connector(Arc::new(tls.client()?));
                let (client, connection) = within(self.config.connect(connector)).await?;
                let connection = tokio::spawn(async move { _ = connection.await });
                Ok(Session { client, connection })
            }
            None => {
                let (client, connection) = within(self.config.connect(NoTls)).await?;
                let connection = tokio::spawn(async move { _ = connection.await });
                Ok(Session { client, connection })
            }
        }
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
