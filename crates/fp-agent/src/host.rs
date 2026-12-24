//! Runs an agent on a real machine: clocks, a file for its state, and a connection to each
//! site.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{
    BadServer, Clock, END_OF_TIME, Incoming, Link, LinkConfig, NotAToken, check_server, random,
    subject, token,
};
use caudalis_proto::field::{AckResult, Command, Hello, Welcome};
use caudalis_proto::{DeviceId, FieldProcessorId, Message, SiteId, Uptime};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::MissedTickBehavior;
use tracing::{error, info, warn};

use crate::session::{SessionStep, SiteSession};
use crate::{
    Agent, AgentConfig, AgentEvent, Detectors, SignDriver, StartError, StateFile, Stations,
};

/// How often to do what is due.
const TICK: Duration = Duration::from_millis(20);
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
    /// The file with the agent's state.
    pub state: PathBuf,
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

/// Talks to a running agent. It stops when the last handle is gone.
pub struct FieldHandle<D> {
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

    /// Everything that happens from now on.
    pub fn events(&self) -> Result<broadcast::Receiver<FieldEvent>, Stopped> {
        let events = self.events.upgrade().ok_or(Stopped)?;
        Ok(events.subscribe())
    }
}

struct Site {
    id: SiteId,
    servers: Vec<String>,
    session: SiteSession,
    link: Option<Link>,
}

/// An agent ready to run.
pub struct FieldRunner<D> {
    id: FieldProcessorId,
    agent: Agent<D, StateFile>,
    stations: Stations<Box<dyn Detectors + Send>>,
    clock: Arc<dyn Clock>,
    sites: Vec<Site>,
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
    });
    let (request_sender, requests) = mpsc::channel(CAPACITY);
    let (inbox_sender, inbox) = mpsc::channel(CAPACITY);
    let (events, _) = broadcast::channel(CAPACITY);
    let handle = FieldHandle {
        requests: request_sender,
        events: events.downgrade(),
    };
    let runner = FieldRunner {
        stations: Stations::new(id.clone(), config.stations, detectors),
        id,
        agent,
        clock,
        sites: sites.collect(),
        // Counts up from here. No other process starts at the same number.
        sessions: random() >> 1,
        inbox,
        inbox_sender,
        requests,
        events,
    };
    Ok((handle, runner))
}

impl<D: SignDriver> FieldRunner<D> {
    /// Runs until every handle is gone.
    pub async fn run(mut self) {
        info!(field_processor = %self.id, "agent started");
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => self.on_tick(),
                Some(message) = self.inbox.recv() => self.on_message(message),
                request = self.requests.recv() => match request {
                    Some(request) => request(&mut self.agent, self.clock.now().uptime),
                    None => break,
                },
            }
            self.report();
            if self.clock.now().uptime == END_OF_TIME {
                error!(field_processor = %self.id, "no clock, so the agent stops");
                break;
            }
        }
        info!(field_processor = %self.id, "agent stopped");
    }

    fn on_tick(&mut self) {
        let now = self.clock.now().uptime;
        for site in &mut self.sites {
            let next_id = || {
                self.sessions += 1;
                self.sessions
            };
            for step in site.session.on_tick(now, random(), next_id) {
                match step {
                    SessionStep::Open(server, id) => {
                        let Some(server) = site.servers.get(server) else {
                            continue;
                        };
                        let link = LinkConfig {
                            id,
                            server: server.clone(),
                            name: format!("field processor {}", self.id),
                            subjects: vec![subject::command(&self.id), subject::welcome(&self.id)],
                        };
                        let inbox = self.inbox_sender.clone();
                        site.link = Some(Link::open(link, self.clock.clone(), inbox));
                    }
                    SessionStep::Hello(session) => {
                        if let Some(link) = &site.link {
                            let hello = Hello { session }.encode_to_vec();
                            link.send(subject::hello(&self.id), hello);
                        }
                    }
                    SessionStep::Down => {
                        info!(field_processor = %self.id, site = %site.id, "site lost");
                        self.agent.on_disconnect(now, &site.id);
                        let _ = self
                            .events
                            .send(FieldEvent::Session(site.id.clone(), false));
                    }
                    SessionStep::Close => site.link = None,
                }
            }
        }
        if let Some(telemetry) = self.stations.take(self.clock.now().wall) {
            self.send_to_sites(&subject::telemetry(&self.id), &telemetry);
        }
        for event in self.agent.on_tick(now) {
            warn!(field_processor = %self.id, ?event, "no site can be reached");
            let _ = self.events.send(FieldEvent::GaveUp(event));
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
                    self.agent.on_connect(now.uptime, site.id.clone());
                    let _ = self.events.send(FieldEvent::Session(site.id.clone(), true));
                }
            }
            return;
        }
        // The only other subject it listens to. A command on a connection that has been
        // given up is no longer answered, as nobody would hear it.
        let up = |site: &&Site| site.session.up().is_some_and(|(_, id)| id == link);
        let Some(site) = self.sites.iter().find(up) else {
            return;
        };
        match Command::decode(message.payload) {
            Ok(command) => {
                let ack = self.agent.on_command(now.wall, &command);
                if let Some(link) = &site.link {
                    link.send(subject::ack(&self.id), ack.encode_to_vec());
                }
                let decided = FieldEvent::Decided(command, ack.result());
                let _ = self.events.send(decided);
            }
            Err(error) => warn!(subject, %error, "undecodable message"),
        }
    }

    /// Sends the report that is due, if any, to every site.
    fn report(&mut self) {
        if let Some(report) = self.agent.take_report(self.clock.now().uptime) {
            self.send_to_sites(&subject::report(&self.id), &report);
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
