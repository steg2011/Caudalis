use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use caudalis_control::{PlanState, RoadModel};
use caudalis_core::{
    Alarm, CommandId, CommandStatus, Commander, DEFAULT_VALIDITY, Dispatch, LogStoreError, Replica,
    ReplicaConfig, SiteConfig, SiteCore, Staged,
};
use caudalis_etcd::{EtcdError, EtcdStore, Installation};
use caudalis_gateway::{Delivery, Gateway, Routes, SessionId};
use caudalis_host::{
    BadServer, BusUser, Clock, END_OF_TIME, Incoming, Link, LinkConfig, Metrics, NotAToken, Tls,
    check_server, random, subject, token,
};
use caudalis_lease::{LeaseConfig, LeaseManager, Scope, StoreReply, StoreRequest};
use caudalis_proto::alarm::AlarmNotes;
use caudalis_proto::field::{Command, CommandAck, Hello, StateReport, Telemetry, Welcome};
use caudalis_proto::log::{Overridden, PeerMessage};
use caudalis_proto::manage::{FieldOrder, FieldOrderAnswer, Heard, MachineReport};
use caudalis_proto::plugin::{LeaseAnswer, LeaseRequest, Seen};
use caudalis_proto::share::{HoldAnswer, HoldRequest};
use caudalis_proto::sign::FieldSigns;
use caudalis_proto::{Bytes, DecodeError, FieldProcessorId, Message, NodeId, Now, SiteId, Uptime};
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot};
use tokio::time::MissedTickBehavior;
use tracing::{debug, error, info, warn};

use crate::LogFile;
use crate::members::Members;
use crate::metrics::{Counts, page};
use crate::plugin_lease::{self, SeenEpoch, WriteLimit};

/// The core of a node that keeps its log in a file.
pub type Core = SiteCore<LogFile>;

/// How often to do what is due.
const TICK: Duration = Duration::from_millis(20);
/// A field processor that has not said hello for this long is gone.
const SESSION_TIMEOUT: Duration = Duration::from_secs(2);
/// How many lease requests of one integration may be under way.
const PLUGIN_REQUESTS: usize = 4;
/// How long to wait for a member of the lease store before the next request goes to another.
const PLUGIN_STORE_TIMEOUT: Duration = Duration::from_millis(250);
/// The lease manager has long given up on a reply that takes this long.
const STORE_TIMEOUT: Duration = Duration::from_secs(1);
/// How many messages, requests or events may wait.
const CAPACITY: usize = 4_096;
/// The same for measurements, which nobody has to read at once.
const TELEMETRY: usize = 32_768;

/// Where a node is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeAddress {
    /// Its site.
    pub site: SiteId,
    /// Its bus server, as `host:port`.
    pub bus: String,
}

/// Settings of one node.
#[derive(Clone, Debug)]
pub struct NodeConfig {
    /// This node.
    pub id: NodeId,
    /// Every node of the installation, this one included.
    pub nodes: BTreeMap<NodeId, NodeAddress>,
    /// The members of the etcd cluster as URLs, nearest first.
    pub etcd: Vec<String>,
    /// What the lease covers.
    pub scope: Scope,
    /// The road.
    pub road: RoadModel,
    /// Which field processor each device is wired to.
    pub routes: Routes,
    /// The file with the event log.
    pub log: PathBuf,
    /// Settings of the core.
    pub site: SiteConfig,
    /// How to prove who this node is to every bus server. `None` only in a lab.
    pub tls: Option<Tls>,
    /// The same for etcd, which has an authority of its own (spec 010, A9).
    pub etcd_tls: Option<Tls>,
    /// The integrations that may ask for a lease here (spec 007).
    pub plugins: BTreeSet<String>,
}

/// Who may use the bus server of this node, and for what (spec 010, A4).
pub fn bus_users(config: &NodeConfig) -> Vec<BusUser> {
    let me = &config.id;
    let from_fields = [
        subject::hello,
        subject::ack,
        subject::report,
        subject::telemetry,
        subject::hold,
        subject::signs,
    ];
    let to_nodes = [
        subject::node_ack,
        subject::node_report,
        subject::node_telemetry,
        subject::node_peer,
        subject::node_alarms,
        subject::node_machine,
        subject::node_order_answer,
        subject::node_hold,
        subject::node_signs,
    ];
    let nodes = config.nodes.keys().map(|node| {
        // Through this server a node reaches this one, and nobody else. Only its own node hears
        // and answers what is said here.
        let mut publish: Vec<_> = to_nodes.iter().map(|subject| subject(me)).collect();
        publish.push(subject::node_command(me, node));
        publish.push(subject::node_order(me, node));
        publish.push(subject::node_held(me, node));
        let mut subscribe = Vec::new();
        if node == me {
            publish.extend([subject::command("*"), subject::welcome("*")]);
            publish.push(subject::plugin_answer("*"));
            publish.extend([subject::field_order("*"), subject::machine_heard("*")]);
            publish.push(subject::held("*"));
            subscribe = own_subjects(me);
        }
        BusUser {
            name: format!("node-{node}"),
            publish,
            subscribe,
        }
    });
    let fields: BTreeSet<_> = config.routes.values().collect();
    let managers = fields.clone().into_iter().map(|field| BusUser {
        name: format!("manager-{field}"),
        publish: vec![
            subject::machine_report(field),
            subject::field_order_answer(field),
        ],
        subscribe: vec![subject::field_order(field), subject::machine_heard(field)],
    });
    let fields = fields.into_iter().map(|field| BusUser {
        name: format!("field-{field}"),
        publish: from_fields.iter().map(|subject| subject(field)).collect(),
        subscribe: vec![
            subject::command(field),
            subject::welcome(field),
            subject::held(field),
        ],
    });
    let plugins = config.plugins.iter().map(|plugin| BusUser {
        name: format!("plugin-{plugin}"),
        publish: vec![subject::plugin_lease(plugin), subject::plugin_seen(plugin)],
        subscribe: vec![subject::plugin_answer(plugin)],
    });
    nodes.chain(fields).chain(managers).chain(plugins).collect()
}

/// Everything for a node comes through its own server.
fn own_subjects(id: &NodeId) -> Vec<String> {
    vec![
        subject::node_command(id, "*"),
        subject::node_ack(id),
        subject::node_report(id),
        subject::node_telemetry(id),
        subject::node_peer(id),
        subject::node_alarms(id),
        subject::hello("*"),
        subject::ack("*"),
        subject::report("*"),
        subject::telemetry("*"),
        subject::plugin_lease("*"),
        subject::plugin_seen("*"),
        subject::node_order(id, "*"),
        subject::node_machine(id),
        subject::node_order_answer(id),
        subject::node_hold(id),
        subject::node_held(id, "*"),
        subject::hold("*"),
        subject::signs("*"),
        subject::node_signs(id),
        subject::machine_report("*"),
        subject::field_order_answer("*"),
    ]
}

/// The node could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The list of nodes lacks this one.
    #[error("node {0} is not in the list of nodes")]
    NotListed(NodeId),
    /// An identifier that cannot be used on the bus.
    #[error("identifier {0}")]
    Identifier(#[from] NotAToken),
    /// The address of a bus server is wrong.
    #[error(transparent)]
    Server(#[from] BadServer),
    /// The event log could not be opened.
    #[error("event log: {0}")]
    Log(#[from] io::Error),
    /// The event log could not be read.
    #[error(transparent)]
    LogContent(#[from] LogStoreError),
    /// An address of an etcd member is wrong.
    #[error(transparent)]
    Etcd(#[from] EtcdError),
}

/// Something that people or other services may want to know at once.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeEvent {
    /// This node may command until the given moment on its own clock. Sent for each renewal.
    Authority {
        /// The epoch.
        epoch: u64,
        /// When that ends.
        until: Uptime,
    },
    /// This node has given up control, or has found that it lost it. After a release that is
    /// earlier than the last `Authority` said, and if it could not reach etcd much later.
    Ended {
        /// The epoch.
        epoch: u64,
    },
    /// Something an operator must be told.
    Alarm(Alarm),
    /// An operator asked for a handover.
    HandoverAsked {
        /// Who.
        operator: String,
        /// The site that is to take control.
        to: SiteId,
        /// Why not, if it was refused.
        refused: Option<String>,
        /// A mismatch that they overrode, or tried to (ADR 0015).
        overridden: Option<Overridden>,
    },
    /// The node runs another version of the road.
    RoadTaken {
        /// The version.
        version: u64,
        /// The assignment in the database that brought it.
        assignment: u64,
    },
}

/// The node has stopped, or is stopping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the node has stopped")]
pub struct Stopped;

/// The name of an integration, and what to tell it.
type PluginAnswer = (String, LeaseAnswer);

type Request = Box<dyn FnOnce(&mut Node) + Send>;

/// Talks to a running node. The node stops when the last handle is gone.
#[derive(Clone)]
pub struct NodeHandle {
    requests: mpsc::Sender<Request>,
    events: broadcast::WeakSender<NodeEvent>,
    telemetry: broadcast::WeakSender<Telemetry>,
}

impl NodeHandle {
    /// Has the node call its core. The answer comes with the commands to send, which leave
    /// at once.
    pub async fn act<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Core, Now) -> (T, Vec<Dispatch>) + Send + 'static,
    ) -> Result<T, Stopped> {
        self.with(|node| {
            let (result, dispatches) = action(&mut node.core, node.clock.now());
            node.dispatch(dispatches);
            result
        })
        .await
    }

    async fn with<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Node) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        let request: Request = Box::new(move |node| {
            // Whoever asked may have gone. What was done counts all the same.
            let _ = reply.send(action(node));
        });
        self.requests.send(request).await.map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }

    /// Has the node run another version of the road. The routes must include those of the version
    /// that the other site runs, and those that [`caudalis_gateway::to_keep`] names (spec 011,
    /// A8). `road` is `None` if only the routes change. `staged` says that only this site is to
    /// run it: then the node may have a reason not to take it, and changes nothing.
    pub async fn load_road(
        &self,
        road: Option<RoadModel>,
        routes: Routes,
        staged: bool,
    ) -> Result<Result<(), Staged>, Stopped> {
        self.with(move |node| {
            // Here, because control may have come since somebody asked.
            if staged {
                node.core.may_take_staged()?;
            }
            node.load_road(road, routes);
            Ok(())
        })
        .await
    }

    /// Has the node call its core for something that sends no commands.
    pub async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&mut Core, Now) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        self.act(|core, now| (question(core, now), Vec::new()))
            .await
    }

    /// The numbers that the node tells of itself (spec 016), and whether it serves operators.
    pub async fn metrics(&self) -> Result<(Metrics, bool), Stopped> {
        self.with(|node| {
            let now = node.clock.now();
            let fields = (node.fields.len(), node.sessions.len());
            let mut page = page(&node.counts, now, &node.core, fields);
            let mut links = page.gauge(
                "caudalis_bus_connected",
                "Whether this node is connected to the bus server of each node.",
            );
            for (server, link) in &node.links {
                links.yes(&[("node", server.as_str())], link.connected());
            }
            node.members.tell(&mut page);
            (page, node.core.serves(now.uptime))
        })
        .await
    }

    /// Everything that happens from now on.
    pub fn events(&self) -> Result<broadcast::Receiver<NodeEvent>, Stopped> {
        let events = self.events.upgrade().ok_or(Stopped)?;
        Ok(events.subscribe())
    }

    /// Everything that the field processors measure and show from now on.
    pub fn telemetry(&self) -> Result<broadcast::Receiver<Telemetry>, Stopped> {
        let telemetry = self.telemetry.upgrade().ok_or(Stopped)?;
        Ok(telemetry.subscribe())
    }

    /// Lets everybody who listens to [`events`](Self::events) know of something that the node
    /// cannot see itself.
    pub fn tell(&self, event: NodeEvent) {
        if let Some(events) = self.events.upgrade() {
            // There may be nobody listening.
            let _ = events.send(event);
        }
    }
}

/// A node ready to run.
pub struct Runner {
    node: Node,
    inbox: mpsc::Receiver<Incoming>,
    replies: mpsc::Receiver<StoreReply>,
    plugin_answers: mpsc::Receiver<PluginAnswer>,
    requests: mpsc::Receiver<Request>,
}

/// Finds what would keep a node from starting that has nothing to do with its road.
pub async fn check(config: &NodeConfig) -> Result<(), StartError> {
    LogFile::open(&config.log)?;
    let installation = Installation {
        lab: config.site.lab,
        network: config.scope.0.clone(),
    };
    EtcdStore::new(&config.etcd, installation, config.etcd_tls.clone()).await?;
    Ok(())
}

/// Prepares a node. It does nothing until [`Runner::run`]. Call it within a Tokio runtime.
pub async fn start(
    config: NodeConfig,
    clock: Arc<dyn Clock>,
) -> Result<(NodeHandle, Runner), StartError> {
    let own = config.nodes.get(&config.id);
    let site = own.ok_or_else(|| StartError::NotListed(config.id.clone()))?;
    let site = site.site.clone();
    for (id, node) in &config.nodes {
        token(id.as_str())?;
        check_server(&node.bus)?;
    }
    for field in config.routes.values() {
        token(field.as_str())?;
    }
    for plugin in &config.plugins {
        token(plugin)?;
    }
    let now = clock.now();
    let installation = Installation {
        lab: config.site.lab,
        network: config.scope.0.clone(),
    };
    let store = EtcdStore::new(&config.etcd, installation, config.etcd_tls).await?;
    let members = Members::watch(&config.etcd, &store, &config.scope);
    let lease = LeaseConfig::new(
        config.scope.clone(),
        config.id.clone(),
        site.clone(),
        config.etcd.len(),
    );
    // Small enough to count up from, and still be an ID that etcd accepts.
    let lease = LeaseManager::new(lease, (random() >> 2) + 1, now.uptime);
    let others = config.nodes.iter().filter(|(id, _)| **id != config.id);
    let others = others.map(|(id, node)| (id.clone(), node.site.clone()));
    let replica = Replica::start(
        ReplicaConfig::new(config.id.clone(), others.collect()),
        LogFile::open(&config.log)?,
        random(),
        now.uptime,
    )?;
    let gateways = config.nodes.keys().cloned().collect();
    let mut core = SiteCore::new(
        config.site,
        Commander::new(lease, gateways, DEFAULT_VALIDITY),
        replica,
        PlanState {
            road: config.road.clone(),
            ..PlanState::default()
        },
    );
    core.set_homes(config.routes.clone());
    let (inbox_sender, inbox) = mpsc::channel(CAPACITY);
    let (reply_sender, replies) = mpsc::channel(CAPACITY);
    let (plugin_answers, answers) = mpsc::channel(CAPACITY);
    let (request_sender, requests) = mpsc::channel(CAPACITY);
    let (events, _) = broadcast::channel(CAPACITY);
    let (telemetry, _) = broadcast::channel(TELEMETRY);
    let handle = NodeHandle {
        requests: request_sender,
        events: events.downgrade(),
        telemetry: telemetry.downgrade(),
    };
    let links = config.nodes.iter().map(|(id, node)| {
        let subjects = if *id == config.id {
            own_subjects(id)
        } else {
            Vec::new()
        };
        let link = LinkConfig {
            id: 0,
            server: node.bus.clone(),
            name: format!("node {}", config.id),
            subjects,
            tls: config.tls.clone(),
        };
        let link = Link::open(link, clock.clone(), inbox_sender.clone());
        (id.clone(), link)
    });
    let node = Node {
        links: links.collect(),
        fields: config.routes.values().cloned().collect(),
        gateway: Gateway::new(config.routes),
        id: config.id,
        site,
        sites: config.nodes.values().map(|n| n.site.clone()).collect(),
        nodes: config.nodes,
        clock,
        core,
        store,
        members,
        said_foreign: false,
        sessions: BTreeMap::new(),
        plugins: config
            .plugins
            .into_iter()
            .map(|name| {
                let plugin = Plugin {
                    requests: Arc::new(Semaphore::new(PLUGIN_REQUESTS)),
                    writes: WriteLimit::default(),
                    seen: Arc::default(),
                };
                (name, plugin)
            })
            .collect(),
        plugin_answers,
        counts: Counts::default(),
        member: Arc::default(),
        store_replies: reply_sender,
        events,
        telemetry,
    };
    let runner = Runner {
        node,
        plugin_answers: answers,
        inbox,
        replies,
        requests,
    };
    Ok((handle, runner))
}

impl Runner {
    /// Runs the node until every handle is gone.
    pub async fn run(mut self) {
        info!(node = %self.node.id, "node started");
        let mut tick = tokio::time::interval(TICK);
        // After a pause it is enough to catch up once.
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => self.node.on_tick(),
                Some(reply) = self.replies.recv() => self.node.on_store_reply(&reply),
                Some((plugin, answer)) = self.plugin_answers.recv() => {
                    let to = self.node.id.clone();
                    self.node.send(&to, subject::plugin_answer(plugin), &answer);
                }
                Some(message) = self.inbox.recv() => self.node.on_message(message),
                request = self.requests.recv() => match request {
                    Some(request) => request(&mut self.node),
                    None => break,
                },
            }
            self.node.pass_on();
            if self.node.clock.now().uptime == END_OF_TIME {
                error!(node = %self.node.id, "no clock, so the node stops");
                break;
            }
        }
        info!(node = %self.node.id, "node stopped");
    }
}

struct Session {
    id: u64,
    heard_at: Uptime,
}

/// What a node keeps for an integration.
struct Plugin {
    /// Limits how much it may ask at once.
    requests: Arc<Semaphore>,
    writes: WriteLimit,
    seen: Arc<SeenEpoch>,
}

struct Node {
    id: NodeId,
    site: SiteId,
    sites: BTreeSet<SiteId>,
    nodes: BTreeMap<NodeId, NodeAddress>,
    fields: BTreeSet<FieldProcessorId>,
    clock: Arc<dyn Clock>,
    core: Core,
    gateway: Gateway,
    store: EtcdStore,
    members: Members,
    /// Operators have been told that the lease store is not ours.
    said_foreign: bool,
    links: BTreeMap<NodeId, Link>,
    sessions: BTreeMap<FieldProcessorId, Session>,
    /// The integrations that may ask for a lease.
    plugins: BTreeMap<String, Plugin>,
    plugin_answers: mpsc::Sender<PluginAnswer>,
    counts: Counts,
    /// The etcd member to ask for plugins. Moves on when one does not answer.
    member: Arc<AtomicUsize>,
    store_replies: mpsc::Sender<StoreReply>,
    events: broadcast::Sender<NodeEvent>,
    telemetry: broadcast::Sender<Telemetry>,
}

impl Node {
    fn on_tick(&mut self) {
        let now = self.clock.now();
        self.counts.ticked(now.uptime);
        self.gateway.on_tick(now.uptime);
        if let Some(request) = self.core.on_tick(now) {
            self.ask_store(request);
        }
        let dispatches = self.core.take_dispatches();
        self.dispatch(dispatches);
        let gone = self
            .sessions
            .extract_if(.., |_, session| {
                now.uptime.since(session.heard_at) >= SESSION_TIMEOUT
            })
            .collect::<Vec<_>>();
        for (field, session) in gone {
            info!(field_processor = %field, "field processor gone");
            self.gateway.on_disconnect(&field, SessionId(session.id));
        }
    }

    fn ask_store(&self, request: StoreRequest) {
        let (store, replies) = (self.store.clone(), self.store_replies.clone());
        tokio::spawn(async move {
            let asked = tokio::time::timeout(STORE_TIMEOUT, store.ask(&request));
            if let Ok(Some(reply)) = asked.await {
                let _ = replies.send(reply).await;
            }
        });
    }

    /// Asks the lease store for an integration.
    fn lease_for_plugin(&mut self, plugin: &str, asked: LeaseRequest) {
        let now = self.clock.now().uptime;
        let Some(known) = self.plugins.get_mut(plugin) else {
            return warn!(plugin, "a plugin that is not configured asks for a lease");
        };
        let (node, site, sites) = (&self.id, &self.site, &self.sites);
        let request = plugin_lease::to_store(plugin, node, site, sites, &known.seen, &asked);
        let Some(mut request) = request else {
            return warn!(plugin, "a lease request that makes no sense");
        };
        let Ok(permit) = known.requests.clone().try_acquire_owned() else {
            return debug!(plugin, "too many lease requests at once");
        };
        if !known.writes.allows(now, &request) {
            return warn!(plugin, "it takes and releases its lease too often");
        }
        let (store, answers) = (self.store.clone(), self.plugin_answers.clone());
        let (member, plugin) = (self.member.clone(), plugin.to_owned());
        let seen = known.seen.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let first = member.load(Ordering::Relaxed);
            request.endpoint = first % store.members();
            let reply = tokio::time::timeout(PLUGIN_STORE_TIMEOUT, store.ask(&request)).await;
            if let Ok(Some(reply)) = reply {
                seen.hear(&reply.outcome);
                let answer = plugin_lease::to_answer(&plugin, &asked, reply.outcome);
                let _ = answers.send((plugin, answer)).await;
            } else {
                // Only once, if several fail together.
                let (order, next) = (Ordering::Relaxed, first.wrapping_add(1));
                let _ = member.compare_exchange(first, next, order, order);
            }
        });
    }

    fn on_store_reply(&mut self, reply: &StoreReply) {
        let now = self.clock.now().uptime;
        self.core.on_store_reply(now, reply);
        let commander = self.core.commander();
        let authority = commander.authority(now);
        if let Some((epoch, until)) = authority.zip(commander.lease().fence_at()) {
            self.tell(NodeEvent::Authority { epoch, until });
        }
    }

    fn load_road(&mut self, road: Option<RoadModel>, routes: Routes) {
        self.fields = routes.values().cloned().collect();
        self.core.set_homes(routes.clone());
        self.gateway.load(routes);
        // Whoever is on neither road any more has no session. One that comes back says hello.
        let gone = self
            .sessions
            .extract_if(.., |field, _| !self.fields.contains(field));
        for (field, session) in gone.collect::<Vec<_>>() {
            self.gateway.on_disconnect(&field, SessionId(session.id));
        }
        if let Some(road) = road {
            info!(node = %self.id, version = road.version, "another road");
            self.core.load_road(road);
        }
    }

    fn dispatch(&mut self, dispatches: Vec<Dispatch>) {
        // What was decided before the fence must also leave before it (spec 005, A10).
        let fence = self.core.commander().lease().fence_at();
        for dispatch in dispatches {
            let bytes = dispatch.command.encode_to_vec();
            for gateway in &dispatch.gateways {
                if let Some(link) = self.links.get(gateway) {
                    let subject = subject::node_command(gateway, &self.id);
                    link.send_before(subject, bytes.clone(), fence.unwrap_or_default());
                }
            }
        }
    }

    /// Sends and tells what followed from the last call to the core.
    fn pass_on(&mut self) {
        let foreign = self.store.is_foreign();
        if foreign != std::mem::replace(&mut self.said_foreign, foreign) && foreign {
            self.core.raise(Alarm::WrongInstallation);
        }
        for alarm in self.core.take_alarms() {
            self.alarm(alarm);
        }
        for news in self.core.take_alarm_news() {
            self.alarm(news);
        }
        for (to, message) in self.core.take_messages() {
            self.send(&to, subject::node_peer(&to), &message);
        }
        if let Some(notes) = self.core.take_alarm_notes(self.clock.now().uptime) {
            for node in self.nodes.keys().filter(|node| **node != self.id) {
                self.send(node, subject::node_alarms(node), &notes);
            }
        }
        for answer in self.core.take_hold_answers() {
            // Each gateway has to know where a device is, whether the field processor is there or not.
            for node in self.nodes.keys() {
                self.send(node, subject::node_held(node, &self.id), &answer);
            }
        }
        for order in self.core.take_orders() {
            // Every way there is (spec 041, A7). The manager carries it out once.
            for node in self.nodes.keys() {
                self.send(node, subject::node_order(node, &self.id), &order);
            }
        }
        // Their plans have been reported by alarms.
        for desk in self.core.take_ended() {
            let epoch = desk.epoch();
            self.counts.ended += desk.end();
            self.tell(NodeEvent::Ended { epoch });
        }
    }

    fn alarm(&mut self, alarm: Alarm) {
        warn!(node = %self.id, kind = alarm.kind(), ?alarm, "alarm");
        *self.counts.alarms.entry(alarm.kind()).or_default() += 1;
        self.tell(NodeEvent::Alarm(alarm));
    }

    fn tell(&self, event: NodeEvent) {
        // There may be nobody listening.
        let _ = self.events.send(event);
    }

    fn send(&self, to: &NodeId, subject: String, message: &impl Message) {
        if let Some(link) = self.links.get(to) {
            link.send(subject, message.encode_to_vec());
        }
    }

    fn on_message(&mut self, message: Incoming) {
        let Incoming {
            subject, payload, ..
        } = message;
        let mut parts = subject.split('.');
        let (kind, name, what) = (parts.next(), parts.next(), parts.next());
        let handled = match (kind, name, what) {
            (Some("node"), _, Some("command")) => Command::decode(payload)
                .map(|command| self.command_from_core(parts.next().unwrap_or_default(), &command)),
            (Some("node"), _, Some("ack")) => {
                CommandAck::decode(payload).map(|ack| self.ack_to_core(&ack))
            }
            (Some("node"), _, Some("report")) => StateReport::decode(payload).map(|report| {
                let report = self.gateway.filter_report(report);
                self.core.on_report(self.clock.now().uptime, &report);
            }),
            (Some("node"), _, Some("telemetry")) => Telemetry::decode(payload).map(|telemetry| {
                let telemetry = self.gateway.filter_telemetry(telemetry);
                self.core.on_telemetry(self.clock.now(), &telemetry);
                if self.telemetry.receiver_count() > 0 {
                    let _ = self.telemetry.send(telemetry);
                }
            }),
            (Some("node"), _, Some("peer")) => PeerMessage::decode(payload)
                .map(|message| self.core.on_peer(self.clock.now().uptime, &message)),
            (Some("node"), _, Some("alarms")) => AlarmNotes::decode(payload)
                .map(|notes| self.core.on_alarm_notes(self.clock.now(), &notes)),
            (Some("node"), _, Some("hold")) => HoldRequest::decode(payload)
                .map(|request| self.core.on_hold_request(self.clock.now(), &request)),
            (Some("node"), _, Some("signs")) => FieldSigns::decode(payload).map(|signs| {
                let signs = self.gateway.filter_signs(signs);
                self.core.on_field_signs(self.clock.now().uptime, signs);
            }),
            (Some("node"), _, Some("held")) => HoldAnswer::decode(payload).map(|answer| {
                let now = self.clock.now().uptime;
                if let Some(field) = self.gateway.on_held(now, &answer) {
                    self.send(&self.id, subject::held(field), &answer);
                }
            }),
            (Some("node"), _, Some("order")) => FieldOrder::decode(payload).map(|order| {
                if let Some(field) = self.fields.get(order.field_processor_id.as_str()) {
                    self.send(&self.id, subject::field_order(field), &order);
                }
            }),
            (Some("node"), _, Some("machine")) => MachineReport::decode(payload).map(|report| {
                let now = self.clock.now().uptime;
                self.core.on_machine_report(now, report);
            }),
            (Some("node"), _, Some("answer")) => {
                FieldOrderAnswer::decode(payload).map(|answer| self.core.on_order_answer(&answer))
            }
            (Some("manager"), Some(field), Some(what)) => {
                let Some(field) = self.fields.get(field) else {
                    warn!(field_processor = field, "message from a stranger's manager");
                    return;
                };
                self.on_manager(field, what, payload)
            }
            (Some("plugin"), Some(plugin), Some("lease")) => {
                LeaseRequest::decode(payload).map(|request| self.lease_for_plugin(plugin, request))
            }
            (Some("plugin"), Some(plugin), Some("seen")) => {
                if !self.plugins.contains_key(plugin) {
                    return warn!(plugin, "a plugin that is not configured tells of cameras");
                }
                let now = self.clock.now().uptime;
                Seen::decode(payload).map(|seen| self.core.on_seen(now, plugin, &seen))
            }
            (Some("field"), Some(field), Some(what)) => {
                let Some(field) = self.fields.get(field).cloned() else {
                    warn!(field_processor = field, "message from a stranger");
                    return;
                };
                match what {
                    "hello" => Hello::decode(payload).map(|hello| self.hello(field, &hello)),
                    "ack" => CommandAck::decode(payload).map(|ack| self.ack_from(&field, &ack)),
                    "report" => {
                        StateReport::decode(payload).map(|report| self.report_from(&field, report))
                    }
                    "hold" => HoldRequest::decode(payload).map(|request| {
                        let request = self.gateway.relay_hold(&field, request);
                        // Only the node in control answers, and any other may be next.
                        for node in self.nodes.keys() {
                            self.send(node, subject::node_hold(node), &request);
                        }
                    }),
                    "signs" => FieldSigns::decode(payload).map(|signs| {
                        let signs = self.gateway.relay_signs(&field, signs);
                        for node in self.nodes.keys() {
                            self.send(node, subject::node_signs(node), &signs);
                        }
                    }),
                    "telemetry" => Telemetry::decode(payload).map(|telemetry| {
                        let telemetry = self.gateway.relay_telemetry(&field, telemetry);
                        self.send_to_site(|node| subject::node_telemetry(node), &telemetry);
                    }),
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        };
        if let Err(error) = handled {
            warn!(subject, %error, "undecodable message");
        }
    }

    /// Passes on what the manager of a field processor says. It may speak only for its own.
    fn on_manager(
        &self,
        field: &FieldProcessorId,
        what: &str,
        payload: Bytes,
    ) -> Result<(), DecodeError> {
        match what {
            "report" => {
                let mut report = MachineReport::decode(payload)?;
                field.as_str().clone_into(&mut report.field_processor_id);
                self.send_to_site(|node| subject::node_machine(node), &report);
                let heard = Heard {
                    node_id: self.id.as_str().to_owned(),
                };
                self.send(&self.id, subject::machine_heard(field), &heard);
            }
            "answer" => {
                let mut answer = FieldOrderAnswer::decode(payload)?;
                field.as_str().clone_into(&mut answer.field_processor_id);
                // Only the node that gave the order knows it.
                for node in self.nodes.keys() {
                    self.send(node, subject::node_order_answer(node), &answer);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn ack_to_core(&mut self, ack: &CommandAck) {
        let id = CommandId::of_ack(ack);
        let desk = self.core.commander().desk();
        let since = desk.and_then(|desk| desk.waits_since(&id));
        let before = desk.and_then(|desk| desk.sent().get(&id)).cloned();
        self.core.on_ack(self.clock.now().uptime, ack);
        let desk = self.core.commander().desk();
        let status = desk.and_then(|desk| desk.sent().get(&id));
        if status == before.as_ref() {
            return;
        }
        let took = since.map(|since| self.clock.now().wall.since(since));
        if let Some(took) = took {
            self.counts.took.add(took);
        }
        // Why it was refused has been logged.
        if status == Some(&CommandStatus::Applied) {
            let CommandId {
                device,
                epoch,
                sequence,
            } = id;
            // Not known if it had been refused or given up before.
            let ms = took.map(|took| took.as_millis());
            let (plan, via) = (&ack.plan_id, &ack.via_site);
            info!(%device, epoch, plan, sequence, ms, via, "command confirmed");
        }
    }

    /// The gateway's part from here on.
    fn command_from_core(&self, from: &str, command: &Command) {
        match self.gateway.on_command(command) {
            Delivery::Forward(field) => {
                let CommandId {
                    device,
                    epoch,
                    sequence,
                } = CommandId::of(command);
                debug!(%device, epoch, sequence, field_processor = %field, "command passed on");
                self.send(&self.id, subject::command(field), command);
            }
            Delivery::NoSession => {}
            Delivery::Refuse(ack) => {
                let from = NodeId::new(from);
                self.send(&from, subject::node_ack(&from), &ack);
            }
        }
    }

    fn hello(&mut self, field: FieldProcessorId, hello: &Hello) {
        let session = Session {
            id: hello.session,
            heard_at: self.clock.now().uptime,
        };
        let known = self.sessions.insert(field.clone(), session);
        if known.is_none_or(|known| known.id != hello.session) {
            info!(field_processor = %field, session = hello.session, "field processor connected");
            self.gateway
                .on_connect(field.clone(), SessionId(hello.session));
        }
        let welcome = Welcome {
            node_id: self.id.as_str().to_owned(),
            session: hello.session,
            settles_unknown: true,
        };
        self.send(&self.id, subject::welcome(&field), &welcome);
    }

    fn ack_from(&self, field: &FieldProcessorId, ack: &CommandAck) {
        if self.gateway.authorises(field, &ack.device_id) {
            let ack = &CommandAck {
                via_site: self.site.as_str().to_owned(),
                ..ack.clone()
            };
            // Only the node that sent the command recognises it (spec 002, A11).
            for node in self.nodes.keys() {
                self.send(node, subject::node_ack(node), ack);
            }
        }
    }

    /// Reports go to this site only. The field processor reports to the other site itself.
    fn report_from(&self, field: &FieldProcessorId, report: StateReport) {
        let report = self.gateway.relay_report(field, report);
        self.send_to_site(|node| subject::node_report(node), &report);
    }

    /// Sends a message to every core of this site.
    fn send_to_site(&self, subject: fn(&NodeId) -> String, message: &impl Message) {
        let here = self
            .nodes
            .iter()
            .filter(|(_, node)| node.site == self.site)
            .map(|(id, _)| id);
        for node in here {
            self.send(node, subject(node), message);
        }
    }
}
