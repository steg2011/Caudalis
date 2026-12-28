//! Runs an agent on a real machine: clocks, a file for its state, and a connection to each
//! site.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use caudalis_host::{
    BadServer, Clock, END_OF_TIME, Incoming, Link, LinkConfig, Metrics, NotAToken, Tls,
    check_server, random, subject, token,
};
use caudalis_proto::field::{
    AckResult, Command, CommandAck, Hello, StateReport, Telemetry, Welcome,
};
use caudalis_proto::share::{HoldAnswer, HoldRequest};
use caudalis_proto::sign::FieldSigns;
use caudalis_proto::{DeviceId, FieldProcessorId, Message, SiteId, Uptime};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::MissedTickBehavior;
use tracing::{error, info, warn};

use crate::session::{MAX_PATIENCE, SessionStep, SiteSession};
use crate::{
    Agent, AgentConfig, AgentEvent, Detectors, Displays, Outbox, Reader, SignDriver, StartError,
    StateFile, Stations,
};

/// How often to do what is due.
const TICK: Duration = Duration::from_millis(20);
/// The release of this program.
const RELEASE: &str = env!("CARGO_PKG_VERSION");
/// How many messages, requests or events may wait.
const CAPACITY: usize = 256;

/// Settings of a field processor's program.
#[derive(Clone, Debug)]
pub struct FieldConfig {
    /// Settings of the agent.
    pub agent: AgentConfig,
    /// The detector stations.
    pub stations: BTreeSet<DeviceId>,
    /// The bus servers of each site, as `host:port`.
    pub sites: BTreeMap<SiteId, Vec<String>>,
    /// How to prove who this is to the sites. `None` only in a lab.
    pub tls: Option<Tls>,
    /// The file with the agent's state.
    pub state: PathBuf,
    /// How long telemetry waits for a site that cannot be reached.
    pub buffer: Duration,
}

/// The program could not start.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// An identifier that cannot be used on the bus.
    #[error("identifier {0}")]
    Identifier(#[from] NotAToken),
    /// The address of a bus server is wrong.
    #[error(transparent)]
    Server(#[from] BadServer),
    /// The agent did not start.
    #[error(transparent)]
    Agent(#[from] StartError),
}

/// Something that happened, for whoever watches.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldEvent {
    /// A command came, and this is what became of it.
    Decided(Command, AckResult),
    /// A site can be reached, or no longer.
    Session(SiteId, bool),
    /// Something was cleared because no site could be reached.
    GaveUp(AgentEvent),
}

/// The program has stopped, or is stopping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the field processor has stopped")]
pub struct Stopped;

type Request<D> = Box<dyn FnOnce(&mut Agent<D, StateFile>, Uptime) + Send>;

/// What the sessions count, for the metrics (spec 016).
#[derive(Default)]
struct Counts {
    /// The answers to commands.
    acks: BTreeMap<&'static str, u64>,
    /// Bytes of telemetry that are kept.
    held: usize,
    /// For each site, whether it can be reached, and how old the oldest telemetry is that it has
    /// not been sent.
    sites: Vec<(SiteId, bool, Duration)>,
}

/// Every answer that an agent gives, and what the metrics call it.
const RESULTS: [(AckResult, &str); 9] = [
    (AckResult::Applied, "applied"),
    (AckResult::AlreadyApplied, "already_applied"),
    (AckResult::StaleEpoch, "stale_epoch"),
    (AckResult::StaleSequence, "stale_sequence"),
    (AckResult::Expired, "expired"),
    (AckResult::ControllerRejected, "controller_rejected"),
    (AckResult::Malformed, "malformed"),
    (AckResult::UnknownDevice, "unknown_device"),
    (AckResult::StorageFailed, "storage_failed"),
];

fn result_name(result: AckResult) -> &'static str {
    let known = RESULTS.iter().find(|(known, _)| *known == result);
    known.map_or("other", |(_, name)| name)
}

type SharedCounts = Arc<Mutex<Counts>>;

fn lock(counts: &SharedCounts) -> MutexGuard<'_, Counts> {
    counts.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Talks to a running agent. It stops when the last handle is gone.
pub struct FieldHandle<D> {
    id: FieldProcessorId,
    counts: SharedCounts,
    requests: mpsc::Sender<Request<D>>,
    events: broadcast::WeakSender<FieldEvent>,
}

impl<D> FieldHandle<D> {
    /// Has the program call its agent.
    pub async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&mut Agent<D, StateFile>, Uptime) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        let request: Request<D> = Box::new(move |agent, now| {
            // Whoever asked may have gone.
            let _ = reply.send(question(agent, now));
        });
        self.requests.send(request).await.map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }

    /// The numbers that the agent tells of itself, and whether it can carry out a command: some
    /// site can be reached, and what it does can be saved.
    pub async fn metrics(&self) -> Result<(Metrics, bool), Stopped>
    where
        D: SignDriver + 'static,
    {
        let mut page = Metrics::default();
        let about = [("field_processor", self.id.as_str()), ("release", RELEASE)];
        page.gauge("caudalis_info", "Always 1. What this program is.")
            .add(&about, 1);
        let (agent, ready) = self.ask(agent_page).await?;
        page.append(&agent);
        let counts = lock(&self.counts);
        let mut sites = page.gauge("caudalis_site_connected", "Whether a site can be reached.");
        for (site, up, _) in &counts.sites {
            sites.yes(&[("site", site.as_str())], *up);
        }
        let mut waits = page.gauge(
            "caudalis_telemetry_waiting_seconds",
            "How old the oldest telemetry is that a site has not been sent.",
        );
        for (site, _, waiting) in &counts.sites {
            waits.time(&[("site", site.as_str())], *waiting);
        }
        page.gauge("caudalis_telemetry_bytes", "How much telemetry is kept.")
            .add(&[], u64::try_from(counts.held).unwrap_or(u64::MAX));
        let mut acks = page.counter(
            "caudalis_command_copies_total",
            "Copies of commands that came, by the answer. Every command comes through each site, and \
             so do the probes to a canary.",
        );
        for (_, name) in RESULTS {
            let count = counts.acks.get(name).copied();
            acks.add(&[("result", name)], count.unwrap_or(0));
        }
        Ok((page, ready))
    }

    /// Everything that happens from now on.
    pub fn events(&self) -> Result<broadcast::Receiver<FieldEvent>, Stopped> {
        let events = self.events.upgrade().ok_or(Stopped)?;
        Ok(events.subscribe())
    }
}

/// What only the agent itself knows.
fn agent_page<D: SignDriver>(agent: &mut Agent<D, StateFile>, now: Uptime) -> (Metrics, bool) {
    let mut page = Metrics::default();
    page.gauge("caudalis_epoch", "The highest epoch that it has seen.")
        .add(&[], agent.highest_epoch());
    page.gauge(
        "caudalis_cut_off_seconds",
        "For how long no site could be reached. Claims are given up after the hold time.",
    )
    .time(&[], agent.cut_off(now));
    page.gauge(
        "caudalis_unsaved",
        "Whether the disk is behind. It refuses commands then.",
    )
    .yes(&[], agent.unsaved());
    let [mut all, mut faulty, mut maintained] = [0; 3];
    for sign in agent.look() {
        all += 1;
        faulty += u64::from(sign.faulty);
        let held = sign
            .slots
            .is_some_and(|slots| slots.local_maintenance.is_some());
        maintained += u64::from(held);
    }
    page.gauge(
        "caudalis_signs",
        "Signs here, those that are dark or do not answer, and those in the hands of somebody at \
         the cabinet.",
    )
    .add(&[("state", "known")], all)
    .add(&[("state", "faulty")], faulty)
    .add(&[("state", "maintenance")], maintained);
    (page, agent.sites_connected() > 0 && !agent.unsaved())
}

struct Site {
    id: SiteId,
    servers: Vec<String>,
    session: SiteSession,
    link: Option<Link>,
    /// The telemetry that it has been sent.
    told: Reader,
    /// How often this link had been connected then.
    connections: u64,
}

/// An agent ready to run.
pub struct FieldRunner<D> {
    id: FieldProcessorId,
    agent: Agent<D, StateFile>,
    stations: Stations<Box<dyn Detectors + Send>>,
    clock: Arc<dyn Clock>,
    sites: Vec<Site>,
    outbox: Outbox,
    counts: SharedCounts,
    tls: Option<Tls>,
    shares: bool,
    sessions: u64,
    inbox: mpsc::Receiver<Incoming>,
    /// For new links.
    inbox_sender: mpsc::Sender<Incoming>,
    requests: mpsc::Receiver<Request<D>>,
    events: broadcast::Sender<FieldEvent>,
}

/// Starts the agent from its file, which shows every saved output again. It connects once
/// it [runs](FieldRunner::run).
pub fn start<D: SignDriver>(
    config: FieldConfig,
    driver: D,
    detectors: Box<dyn Detectors + Send>,
    clock: Arc<dyn Clock>,
) -> Result<(FieldHandle<D>, FieldRunner<D>), HostError> {
    let id = config.agent.id.clone();
    token(id.as_str())?;
    for server in config.sites.values().flatten() {
        check_server(server)?;
    }
    let shares = !config.agent.shared.is_empty();
    let started = clock.now();
    let now = started.uptime;
    let agent = Agent::start(
        config.agent,
        driver,
        StateFile(config.state),
        caudalis_host::random(),
        started,
    )?;
    let sites = config.sites.into_iter().map(|(id, servers)| Site {
        id,
        session: SiteSession::new(servers.len(), now),
        servers,
        link: None,
        told: Reader::default(),
        connections: 0,
    });
    let (request_sender, requests) = mpsc::channel(CAPACITY);
    let (inbox_sender, inbox) = mpsc::channel(CAPACITY);
    let (events, _) = broadcast::channel(CAPACITY);
    let sites: Vec<_> = sites.collect();
    // Known from the start, before anybody asks.
    let unreached = sites
        .iter()
        .map(|site: &Site| (site.id.clone(), false, Duration::ZERO));
    let counts = Arc::new(Mutex::new(Counts {
        sites: unreached.collect(),
        ..Counts::default()
    }));
    let handle = FieldHandle {
        id: id.clone(),
        counts: counts.clone(),
        requests: request_sender,
        events: events.downgrade(),
    };
    let runner = FieldRunner {
        stations: Stations::new(id.clone(), config.stations, detectors),
        id,
        agent,
        clock,
        sites,
        outbox: Outbox::new(config.buffer),
        counts,
        tls: config.tls,
        shares,
        // Counts up from here. No other process starts at the same number.
        sessions: random() >> 1,
        inbox,
        inbox_sender,
        requests,
        events,
    };
    Ok((handle, runner))
}

impl<D: SignDriver + Send + 'static> FieldRunner<D> {
    /// Runs until every handle is gone. The agent runs on a thread of its own, because it
    /// waits for its signs, and the sessions with the sites must not wait with it.
    pub async fn run(self) {
        let id = self.id;
        info!(field_processor = %id, "agent started");
        let (done_sender, mut done) = mpsc::unbounded_channel();
        let worker = Worker {
            agent: self.agent,
            clock: self.clock.clone(),
            commands: VecDeque::new(),
            displays: Displays::default(),
            done: done_sender,
        };
        let worker = match WorkerThread::start(worker) {
            Ok(worker) => worker,
            Err(error) => return error!(field_processor = %id, %error, "no thread for the agent"),
        };
        let mut requests = self.requests;
        let mut inbox = self.inbox;
        let mut sessions = Sessions {
            id,
            stations: self.stations,
            clock: self.clock,
            sites: self.sites,
            outbox: self.outbox,
            counts: self.counts,
            tls: self.tls,
            shares: self.shares,
            last_id: self.sessions,
            inbox: self.inbox_sender,
            events: self.events,
            worker,
        };
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => sessions.on_tick(),
                Some(message) = inbox.recv() => sessions.on_message(message),
                done = done.recv() => match done {
                    Some(done) => sessions.on_done(done),
                    None => break,
                },
                request = requests.recv() => match request {
                    Some(request) => sessions.worker.send(Work::Ask(request)),
                    None => break,
                },
            }
            if sessions.clock.now().uptime == END_OF_TIME {
                error!(field_processor = %sessions.id, "no clock, so the agent stops");
                break;
            }
        }
        info!(field_processor = %sessions.id, "agent stopped");
    }
}

/// What the sessions tell the agent.
enum Work<D> {
    /// A command, and the connection on which it came.
    Command(u64, Command),
    /// The site, and whether it settles what is unknown.
    Connected(Uptime, SiteId, bool),
    Disconnected(Uptime, SiteId),
    /// What it may go on driving.
    Held(HoldAnswer),
    Ask(Request<D>),
}

/// What the agent tells the sessions.
enum Done {
    /// It has decided on a command that came on this connection.
    Decided(u64, Command, CommandAck),
    Report(StateReport),
    /// It asks what it may go on driving.
    Hold(HoldRequest),
    /// What its signs are.
    Signs(FieldSigns),
    /// What signs show now, and did not before.
    Shown(Telemetry),
    GaveUp(AgentEvent),
}

/// The agent on its thread.
struct Worker<D> {
    agent: Agent<D, StateFile>,
    clock: Arc<dyn Clock>,
    /// Those that wait, because the signs take their time.
    commands: VecDeque<(u64, Command)>,
    displays: Displays,
    done: mpsc::UnboundedSender<Done>,
}

impl<D: SignDriver> Worker<D> {
    fn run(mut self, work: &Receiver<Work<D>>) {
        let mut tick_at = self.clock.now().uptime;
        loop {
            let wait = if self.commands.is_empty() {
                tick_at.since(self.clock.now().uptime)
            } else {
                Duration::ZERO
            };
            match work.recv_timeout(wait) {
                Ok(work) => self.take(work),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // All that has come, so that nobody who asks, and no session, waits for more
            // than one command.
            loop {
                match work.try_recv() {
                    Ok(work) => self.take(work),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if let Some((link, command)) = self.commands.pop_front() {
                self.agent.check_rights(self.clock.now().uptime);
                // The clock as it is now: the command may have expired while it waited.
                let ack = self.agent.on_command(self.clock.now().wall, &command);
                self.tell(Done::Decided(link, command, ack));
            }
            let now = self.clock.now().uptime;
            if now == END_OF_TIME {
                return;
            }
            if now >= tick_at {
                tick_at = now + TICK;
                for event in self.agent.on_tick(now) {
                    self.tell(Done::GaveUp(event));
                }
            }
            if let Some(report) = self.agent.take_report(self.clock.now().uptime) {
                self.tell(Done::Report(report));
            }
            // After the report, so that a site knows how a device was when it hears that it is free.
            if let Some(request) = self.agent.take_hold_request(self.clock.now().uptime) {
                self.tell(Done::Hold(request));
            }
            if let Some(signs) = self.agent.take_signs(self.clock.now().uptime) {
                self.tell(Done::Signs(signs));
            }
            let (boot, showing) = (self.agent.boot(), self.agent.showing());
            if let Some(shown) = self.displays.look(self.clock.now().wall, boot, showing) {
                self.tell(Done::Shown(shown));
            }
        }
    }

    fn take(&mut self, work: Work<D>) {
        self.agent.check_rights(self.clock.now().uptime);
        match work {
            Work::Command(_, command) if self.commands.len() >= CAPACITY => {
                warn!(
                    device = command.device_id,
                    "too many commands wait; one is dropped"
                );
            }
            Work::Command(link, command) => self.commands.push_back((link, command)),
            Work::Connected(at, site, settles_unknown) => {
                self.agent.on_connect(at, site, settles_unknown);
                if let Some(shown) = self
                    .displays
                    .again(self.clock.now().wall, self.agent.boot())
                {
                    self.tell(Done::Shown(shown));
                }
            }
            Work::Disconnected(at, site) => self.agent.on_disconnect(at, &site),
            Work::Held(answer) => {
                let now = self.clock.now().uptime;
                self.agent.on_hold_answer(now, &answer);
            }
            Work::Ask(request) => request(&mut self.agent, self.clock.now().uptime),
        }
    }

    fn tell(&self, done: Done) {
        // If nobody listens, the program ends.
        let _ = self.done.send(done);
    }
}

/// The agent's thread. It ends with this, after the command in hand.
struct WorkerThread<D> {
    work: Option<Sender<Work<D>>>,
    thread: Option<JoinHandle<()>>,
}

impl<D: SignDriver + Send + 'static> WorkerThread<D> {
    fn start(worker: Worker<D>) -> io::Result<Self> {
        let (sender, work) = channel();
        let thread = std::thread::Builder::new().name("agent".into());
        Ok(Self {
            work: Some(sender),
            thread: Some(thread.spawn(move || worker.run(&work))?),
        })
    }
}

impl<D> WorkerThread<D> {
    fn send(&self, work: Work<D>) {
        if let Some(sender) = &self.work {
            // If it has ended, the program does too.
            let _ = sender.send(work);
        }
    }
}

impl<D> Drop for WorkerThread<D> {
    fn drop(&mut self) {
        self.work.take();
        // Whoever starts the agent again from the same file must not find two at work.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The connections to the sites.
struct Sessions<D> {
    tls: Option<Tls>,
    /// Others could drive some of its devices too.
    shares: bool,
    id: FieldProcessorId,
    stations: Stations<Box<dyn Detectors + Send>>,
    clock: Arc<dyn Clock>,
    sites: Vec<Site>,
    /// Telemetry, also for the sites that cannot be reached.
    outbox: Outbox,
    counts: SharedCounts,
    last_id: u64,
    /// For new links.
    inbox: mpsc::Sender<Incoming>,
    events: broadcast::Sender<FieldEvent>,
    worker: WorkerThread<D>,
}

impl<D> Sessions<D> {
    fn on_tick(&mut self) {
        let now = self.clock.now().uptime;
        for site in &mut self.sites {
            let next_id = || {
                self.last_id += 1;
                self.last_id
            };
            for step in site.session.on_tick(now, random(), next_id) {
                match step {
                    SessionStep::Open(server, id) => {
                        let Some(server) = site.servers.get(server) else {
                            continue;
                        };
                        let mut subjects =
                            vec![subject::command(&self.id), subject::welcome(&self.id)];
                        // A bus of an older release does not let it hear this.
                        if self.shares {
                            subjects.push(subject::held(&self.id));
                        }
                        let link = LinkConfig {
                            id,
                            server: server.clone(),
                            name: format!("field processor {}", self.id),
                            subjects,
                            tls: self.tls.clone(),
                        };
                        let inbox = self.inbox.clone();
                        let clock = self.clock.clone();
                        site.link = Some(Link::open_within(link, MAX_PATIENCE, clock, inbox));
                    }
                    SessionStep::Hello(session) => {
                        if let Some(link) = &site.link {
                            let hello = Hello { session }.encode_to_vec();
                            link.send(subject::hello(&self.id), hello);
                        }
                    }
                    SessionStep::Down => {
                        info!(field_processor = %self.id, site = %site.id, "site lost");
                        Outbox::lost(now, &mut site.told);
                        self.worker.send(Work::Disconnected(now, site.id.clone()));
                        let _ = self
                            .events
                            .send(FieldEvent::Session(site.id.clone(), false));
                    }
                    SessionStep::Close => site.link = None,
                }
            }
        }
        if let Some(telemetry) = self.stations.take(self.clock.now().wall) {
            self.outbox.push(now, &telemetry);
        }
        self.send_telemetry();
        let sites = self.sites.iter().map(|site| {
            let waiting = self.outbox.waits(now, &site.told);
            (site.id.clone(), site.session.up().is_some(), waiting)
        });
        let sites = sites.collect();
        let mut counts = lock(&self.counts);
        (counts.sites, counts.held) = (sites, self.outbox.bytes());
    }

    /// Sends each site what it has not been sent yet.
    fn send_telemetry(&mut self) {
        let now = self.clock.now().uptime;
        for site in &mut self.sites {
            if site.session.up().is_some()
                && let Some(link) = &site.link
            {
                // It may have been broken for so short a time that the session has not noticed.
                let connections = link.connections();
                if site.connections != connections {
                    site.connections = connections;
                    Outbox::lost(now, &mut site.told);
                }
                if let Some(telemetry) = self.outbox.take(now, &mut site.told) {
                    link.send(subject::telemetry(&self.id), telemetry);
                }
            }
        }
    }

    fn on_message(&mut self, message: Incoming) {
        let now = self.clock.now();
        let (link, subject) = (message.link, message.subject);
        if subject == subject::welcome(&self.id) {
            let Ok(welcome) = Welcome::decode(message.payload) else {
                return warn!(subject, "undecodable message");
            };
            for site in &mut self.sites {
                if site.session.on_welcome(now.uptime, welcome.session) {
                    info!(field_processor = %self.id, site = %site.id, node = welcome.node_id, "connected");
                    let settles = welcome.settles_unknown;
                    self.worker
                        .send(Work::Connected(now.uptime, site.id.clone(), settles));
                    let _ = self.events.send(FieldEvent::Session(site.id.clone(), true));
                }
            }
            return;
        }
        // A command, or what it may drive, on a connection that has been
        // given up is no longer answered, as nobody would hear it.
        if self.site(link).is_none() {
            return;
        }
        if subject == subject::held(&self.id) {
            match HoldAnswer::decode(message.payload) {
                Ok(answer) => self.worker.send(Work::Held(answer)),
                Err(error) => warn!(subject, %error, "undecodable message"),
            }
            return;
        }
        match Command::decode(message.payload) {
            Ok(command) => self.worker.send(Work::Command(link, command)),
            Err(error) => warn!(subject, %error, "undecodable message"),
        }
    }

    /// The site that can be reached over this connection.
    fn site(&self, link: u64) -> Option<&Site> {
        let up = |site: &&Site| site.session.up().is_some_and(|(_, id)| id == link);
        self.sites.iter().find(up)
    }

    fn on_done(&mut self, done: Done) {
        match done {
            Done::Decided(link, command, ack) => {
                if let Some(link) = self.site(link).and_then(|site| site.link.as_ref()) {
                    link.send(subject::ack(&self.id), ack.encode_to_vec());
                }
                *lock(&self.counts)
                    .acks
                    .entry(result_name(ack.result()))
                    .or_default() += 1;
                let decided = FieldEvent::Decided(command, ack.result());
                let _ = self.events.send(decided);
            }
            Done::Report(report) => self.send_to_sites(&subject::report(&self.id), &report),
            Done::Hold(request) => self.send_to_sites(&subject::hold(&self.id), &request),
            Done::Signs(signs) => self.send_to_sites(&subject::signs(&self.id), &signs),
            Done::Shown(mut shown) => {
                self.id.as_str().clone_into(&mut shown.field_processor_id);
                self.outbox.push(self.clock.now().uptime, &shown);
                self.send_telemetry();
            }
            Done::GaveUp(event) => {
                warn!(field_processor = %self.id, ?event, "no site can be reached");
                let _ = self.events.send(FieldEvent::GaveUp(event));
            }
        }
    }

    /// Sends a message to every site that can be reached.
    fn send_to_sites(&self, subject: &str, message: &impl Message) {
        let message = message.encode_to_vec();
        for site in &self.sites {
            if site.session.up().is_some()
                && let Some(link) = &site.link
            {
                link.send(subject.to_owned(), message.clone());
            }
        }
    }
}
