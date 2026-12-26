use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::{Extension, Router};
use caudalis_core::{Dispatch, LogStore, SiteCore};
use caudalis_host::{random, server_with};
use caudalis_node::{Core, LogFile, NodeEvent, NodeHandle, Stopped};
use caudalis_proto::api::HistoryStatus;
use caudalis_proto::{DeviceId, Now};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Builder;
use tokio::sync::{broadcast, oneshot, watch};
use tokio::time::MissedTickBehavior;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tracing::{debug, error, info, warn};

use crate::board::{Board, Seen, look};
use crate::visitors::{Patient, Visitors};
use crate::{Operators, routes};

/// How often readers get something new.
const REFRESH: Duration = Duration::from_millis(250);
/// A node that takes longer to answer hangs.
const HANGS: Duration = Duration::from_secs(1);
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
    /// How it goes with the history, if the node writes one.
    pub history: Option<watch::Receiver<HistoryStatus>>,
    /// What else to serve, to anybody: the files of a user interface. What it has no route for goes
    /// to the API.
    pub pages: Option<Router>,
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

    /// Lets those who listen know of something.
    fn tell(&self, event: NodeEvent);

    /// Whether [`change_group`](Self::change_group) works. A node of an installation cannot: it only reads
    /// versions of the road (spec 036, A8).
    fn can_change_groups(&self) -> bool {
        false
    }

    /// Has these speed signs act together, or leaves it to the distance.
    fn change_group(
        &self,
        _signs: Vec<DeviceId>,
        _by_distance: bool,
    ) -> impl Future<Output = Result<GroupChange, Stopped>> + Send {
        std::future::ready(Ok(GroupChange::NotHere))
    }
}

/// What came of a change of a group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupChange {
    /// This version of the road has it.
    Done(u64),
    /// It makes no sense, and this is why.
    Refused(String),
    /// This node may not write versions of the road.
    NotHere,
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

    fn tell(&self, event: NodeEvent) {
        Self::tell(self, event);
    }
}

/// What every request needs.
pub(crate) struct App<S> {
    pub site: S,
    pub operators: Operators,
    /// Part of the IDs of proposals (spec 008, A8).
    pub start: u64,
    history: Option<watch::Receiver<HistoryStatus>>,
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
        let seen = reader.seen.clone();
        let asked = self
            .site
            .act(move |core, now| ((look(core, now, seen), now.wall), Vec::new()));
        // From here on nothing waits, so a request that is given up loses no change.
        match tokio::time::timeout(HANGS, asked).await {
            Ok(Ok(((mut look, seen), wall))) => {
                look.status.history = self.history.as_ref().map(|h| h.borrow().clone());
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
        // Here, so that no alarm is missed from now on.
        let events = site.events().map_err(std::io::Error::other)?;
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
                    () = run(site, events, config, listener) => {}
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
    events: broadcast::Receiver<NodeEvent>,
    config: ApiConfig,
    listener: TcpListener,
) {
    let app = Arc::new(App {
        site,
        operators: config.operators,
        start: random(),
        history: config.history,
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
        () = accept(app.clone(), listener, config.tls, config.pages) => {}
    }
}

async fn accept(
    app: Arc<App<impl Site>>,
    listener: TcpListener,
    tls: Option<(PathBuf, PathBuf)>,
    pages: Option<Router>,
) {
    let api = routes::router(app);
    let router = match pages {
        Some(pages) => pages.fallback_service(api),
        None => api,
    };
    let visitors = Visitors::new();
    loop {
        // Everybody is let in at once. A request that waits outside until there is a place
        // could be carried out long after its sender has given up.
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                // Out of file descriptors, most likely. Waiting gives some a chance to close.
                warn!(%error, "connection not accepted");
                tokio::time::sleep(REFRESH).await;
                continue;
            }
        };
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
        let (visitor, sent_away) = visitors.enter();
        let router = router.clone().layer(Extension(visitor));
        tokio::spawn(async move {
            let stream = Patient::new(stream);
            tokio::select! {
                () = welcome(stream, config, router) => {}
                () = sent_away => debug!("a stranger was sent away"),
            }
        });
    }
}

async fn welcome(stream: Patient<TcpStream>, tls: Option<ServerConfig>, router: Router) {
    let Some(tls) = tls else {
        return serve(stream, router).await;
    };
    // Whoever takes too long is sent away as a stranger.
    match TlsAcceptor::from(Arc::new(tls)).accept(stream).await {
        Ok(stream) => serve(stream, router).await,
        Err(error) => debug!(%error, "no TLS connection"),
    }
}

async fn serve(stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static, router: Router) {
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router))
        .with_upgrades();
    if let Err(error) = connection.await {
        debug!(%error, "connection ended");
    }
}
