use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::Router;
use caudalis_core::{Dispatch, LogStore, SiteCore};
use caudalis_host::{random, server_with};
use caudalis_node::{Core, LogFile, NodeEvent, NodeHandle, Stopped};
use caudalis_proto::Now;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tokio::sync::{Semaphore, broadcast, oneshot};
use tokio::time::MissedTickBehavior;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, error, info, warn};

use crate::board::{Board, Seen, look};
use crate::{Operators, routes};

/// How often readers get something new.
const REFRESH: Duration = Duration::from_millis(250);
/// A node that takes longer to answer hangs.
const HANGS: Duration = Duration::from_secs(1);
/// How many connections there may be.
const CONNECTIONS: usize = 512;
/// How long a client may take to send the head of a request, or its next one.
const HEAD: Duration = Duration::from_secs(20);

/// Settings of the API.
#[derive(Clone, Debug)]
pub struct ApiConfig {
    /// Where to listen.
    pub listen: SocketAddr,
    /// The files with the certificate and the key. Without them it speaks plain HTTP.
    pub tls: Option<(PathBuf, PathBuf)>,
    /// Who may use it. If there is nobody, nobody can.
    pub operators: Operators,
}

/// The node that the API serves.
pub trait Site: Send + Sync + 'static {
    /// Where its core keeps the event log.
    type Log: LogStore + 'static;

    /// Has the node call its core, and send the commands that come with the answer.
    fn act<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut SiteCore<Self::Log>, Now) -> (T, Vec<Dispatch>) + Send + 'static,
    ) -> impl Future<Output = Result<T, Stopped>> + Send;

    /// Everything that happens from now on.
    fn events(&self) -> Result<broadcast::Receiver<NodeEvent>, Stopped>;
}

impl Site for NodeHandle {
    type Log = LogFile;

    async fn act<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Core, Now) -> (T, Vec<Dispatch>) + Send + 'static,
    ) -> Result<T, Stopped> {
        Self::act(self, action).await
    }

    fn events(&self) -> Result<broadcast::Receiver<NodeEvent>, Stopped> {
        Self::events(self)
    }
}

/// What every request needs.
pub(crate) struct App<S> {
    pub site: S,
    pub operators: Operators,
    /// Part of the IDs of proposals (spec 008, A8).
    pub start: u64,
    board: Mutex<Board>,
    reader: tokio::sync::Mutex<Reader>,
}

struct Reader {
    seen: Seen,
    events: broadcast::Receiver<NodeEvent>,
}

impl<S: Site> App<S> {
    pub fn board(&self) -> MutexGuard<'_, Board> {
        // Nothing that is done under the lock can leave it half done.
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Brings the copy up to date.
    pub async fn refresh(&self) -> Result<(), Stopped> {
        let mut reader = self.reader.lock().await;
        let seen = reader.seen;
        let asked = self
            .site
            .act(move |core, now| ((look(core, now, seen), now.wall), Vec::new()));
        // From here on nothing waits, so a request that is given up loses no change.
        match tokio::time::timeout(HANGS, asked).await {
            Ok(Ok(((look, seen), wall))) => {
                reader.seen = seen;
                let mut alarms = Vec::new();
                loop {
                    match reader.events.try_recv() {
                        Ok(NodeEvent::Alarm(alarm)) => alarms.push((wall.as_millis(), alarm)),
                        Ok(_) => {}
                        Err(broadcast::error::TryRecvError::Lagged(lost)) => {
                            warn!(lost, "events lost");
                        }
                        Err(_) => break,
                    }
                }
                self.board().take(look, &alarms);
                Ok(())
            }
            Ok(Err(stopped)) => {
                self.board().lost();
                Err(stopped)
            }
            Err(_) => {
                warn!("the node does not answer");
                self.board().lost();
                Ok(())
            }
        }
    }
}

/// The running API. It stops when this is dropped, or when the node stops.
pub struct Api {
    address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Api {
    /// Serves a node, on a thread of its own (spec 008, A4).
    pub fn start(site: impl Site, config: ApiConfig) -> std::io::Result<Self> {
        // Here, so that the caller learns of an address that cannot be used.
        let listener = std::net::TcpListener::bind(config.listen)?;
        listener.set_nonblocking(true)?;
        // Read again for each connection, but a mistake should be known at once.
        if let Some((certificate, key)) = &config.tls {
            server_with(certificate, key).map_err(std::io::Error::other)?;
        }
        let address = listener.local_addr()?;
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let (stop, stopped) = oneshot::channel();
        let thread = std::thread::Builder::new().name("api".to_owned());
        let thread = thread.spawn(move || {
            runtime.block_on(async {
                let listener = match TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => return error!(%error, "operator API not started"),
                };
                tokio::select! {
                    () = run(site, config.operators, listener, config.tls) => {}
                    _ = stopped => {}
                }
            });
            runtime.shutdown_background();
        })?;
        info!(%address, "operator API started");
        Ok(Self {
            address,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            warn!("the operator API had failed");
        }
    }
}

async fn run(
    site: impl Site,
    operators: Operators,
    listener: TcpListener,
    tls: Option<(PathBuf, PathBuf)>,
) {
    let Ok(events) = site.events() else {
        return;
    };
    let app = Arc::new(App {
        site,
        operators,
        start: random(),
        board: Mutex::new(Board::new()),
        reader: tokio::sync::Mutex::new(Reader {
            seen: Seen::default(),
            events,
        }),
    });
    let refresh = async {
        let mut tick = tokio::time::interval(REFRESH);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        while app.refresh().await.is_ok() {
            tick.tick().await;
        }
        info!("the node has stopped, and the operator API with it");
    };
    tokio::select! {
        () = refresh => {}
        () = accept(app.clone(), listener, tls) => {}
    }
}

async fn accept(app: Arc<App<impl Site>>, listener: TcpListener, tls: Option<(PathBuf, PathBuf)>) {
    let service = TowerToHyperService::new(routes::router(app));
    let connections = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let Ok(permit) = connections.clone().acquire_owned().await else {
            return;
        };
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                // Out of file descriptors, most likely. Waiting gives some a chance to close.
                warn!(%error, "connection not accepted");
                tokio::time::sleep(REFRESH).await;
                continue;
            }
        };
        let service = service.clone();
        // Read again each time, so that they can be replaced.
        let config = tls
            .as_ref()
            .map(|(certificate, key)| server_with(certificate, key));
        let config = match config.transpose() {
            Ok(config) => config,
            Err(error) => {
                // Until somebody puts it right.
                error!(%error, "connection refused");
                continue;
            }
        };
        tokio::spawn(async move {
            let _permit = permit;
            let Some(config) = config else {
                return serve(stream, service).await;
            };
            let accepted = TlsAcceptor::from(Arc::new(config)).accept(stream);
            match tokio::time::timeout(HEAD, accepted).await {
                Ok(Ok(stream)) => serve(stream, service).await,
                Ok(Err(error)) => debug!(%error, "no TLS connection"),
                Err(_) => debug!("no TLS connection in time"),
            }
        });
    }
}

async fn serve(
    stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    service: TowerToHyperService<Router>,
) {
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    if let Err(error) = connection.await {
        debug!(%error, "connection ended");
    }
}
