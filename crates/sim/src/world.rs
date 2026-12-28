use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{Changes, Incident, PlanState, Proposal, RoadModel, SpeedRules, fixture};
use caudalis_core::{
    Alarm, ClearError, CommandDesk, CommandId, Commander, ConfirmError, Course, DEFAULT_VALIDITY,
    Dispatch, HandoverError, HoldTimes, NotInControl, PLAN_TIMEOUT, Probe, ProposalId,
    ProposeError, Replica, ReplicaConfig, RoadSource, Setting, SiteConfig, SiteCore, Source,
};
use caudalis_fp_agent::{
    ALGORITHM_HOLD, Agent, AgentConfig, CLAIM_HOLD, Detectors, DeviceConfig, DeviceKind,
    MOST_DEVICES, Reading, SignDriver, Stations,
};
use caudalis_fp_manager::Manager;
use caudalis_gateway::{Delivery, Gateway, Routes, SessionId, to_keep};
use caudalis_lease::{LeaseConfig, LeaseManager, Scope, StoreOutcome, StoreReply, StoreRequest};
use caudalis_proto::alarm::AlarmNotes;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{Command, CommandAck, OutputValue, StateReport, Telemetry};
use caudalis_proto::log::peer_message::Body;
use caudalis_proto::log::{LogRecord, Overridden, PeerMessage, Records};
use caudalis_proto::share::{HoldAnswer, HoldRequest, Holding};
use caudalis_proto::sign::FieldSigns;
use caudalis_proto::{
    Bytes, DecodeError, DeviceId, EventId, FieldProcessorId, IncidentId, Message, Now, PlanId,
    SiteId, Timestamp, Uptime,
};

use crate::etcd::EtcdCluster;
use crate::log_disk::deadly;
use crate::managers::SimMachine;
use crate::sessions::{Session, SessionChange};
use crate::signs::{Road, SignChange};
use crate::versions::translate;
use crate::workload::DEADLY_ENTITY;
use crate::{
    Endpoint, Entry, Event, History, LinkProfile, Mix, Network, NodeClock, Release, Rng,
    SimDetectors, SimDisk, SimLogDisk, SimSigns,
};

/// The site nodes, and the site each is at.
pub(crate) const NODES: [(&str, &str); 4] = [("a1", "a"), ("a2", "a"), ("b1", "b"), ("b2", "b")];

/// The witness. It runs an etcd member and nothing else.
pub const WITNESS: &str = "w";

/// How often timers are looked at.
const TICK: Duration = Duration::from_millis(20);

/// How long etcd takes to commit a write to a majority.
const COMMIT: Duration = Duration::from_millis(20);

/// How to set up a world.
#[derive(Clone, Debug)]
pub struct WorldConfig {
    /// When it begins.
    pub start: Timestamp,
    /// Links between field processors and site nodes.
    pub field_links: LinkProfile,
    /// Links between the sites, and to the witness.
    pub wan: LinkProfile,
    /// Links between the two nodes of a site.
    pub lan: LinkProfile,
    /// The etcd member that leads at the start.
    pub etcd_leader: Endpoint,
    /// The field processors and the devices on each.
    pub fields: BTreeMap<FieldProcessorId, BTreeMap<DeviceId, DeviceConfig>>,
    /// The detector stations on each field processor.
    pub stations: BTreeMap<FieldProcessorId, BTreeSet<DeviceId>>,
    /// The road every node starts with.
    pub road: RoadModel,
    /// The machines that run another release, if any do.
    pub mix: Option<Mix>,
    /// Whether the field processors start with nothing saved. If not, they have run before, and no
    /// sign is blank.
    pub new_cabinets: bool,
    /// How long a field processor alone keeps its algorithm slots.
    pub algorithm_timeout: Duration,
    /// How long a field processor alone keeps operator and plan claims.
    pub claim_hold: Duration,
    /// How long the signs of a plan have to acknowledge.
    pub plan_timeout: Duration,
    /// Devices that a field processor could drive beside its own, because they are on the network
    /// (ADR 0022).
    pub guests: BTreeMap<FieldProcessorId, BTreeSet<DeviceId>>,
    /// How many devices each field processor can carry.
    pub most: u32,
    /// How long the right to such a device lasts.
    pub hold: HoldTimes,
    /// How many steps the gate asks for before control goes to something newer. With 0 it only keeps
    /// out what differs.
    pub shadow_steps: u64,
}

/// The devices on a road, with what each shows by default.
pub(crate) fn devices_of(road: &RoadModel) -> impl Iterator<Item = (u32, DeviceId, DeviceConfig)> {
    let gantries = road.corridors.values().flat_map(|c| {
        c.gantries
            .iter()
            .map(move |g| (c.normal_at(g.position_m), g))
    });
    gantries.flat_map(|(normal, gantry)| {
        let device = |kind, default: Value, fallback: Option<Value>| DeviceConfig {
            kind,
            default: default.into(),
            fallback: fallback.map(Into::into),
        };
        let speed = device(
            DeviceKind::Speed,
            Value::SpeedKmh(normal),
            Some(Value::SpeedKmh(normal - 10)),
        );
        let lane = device(DeviceKind::Lane, Value::SpeedKmh(normal), None);
        let message = device(DeviceKind::Message, Value::Text(String::new()), None);
        let speeds = gantry.speed.iter().map(move |id| (id, speed.clone()));
        let lanes = gantry.lanes.values().map(move |id| (id, lane.clone()));
        let messages = gantry.message.iter().map(move |id| (id, message.clone()));
        let all = speeds.chain(lanes).chain(messages);
        all.map(|(id, config)| (gantry.position_m, id.clone(), config))
    })
}

impl WorldConfig {
    /// Two field processors, which between them have two of each kind of sign, on field
    /// links with the given profile. Other links are good.
    pub fn small(field_links: LinkProfile) -> Self {
        let mut road = fixture::road();
        for corridor in road.corridors.values_mut() {
            corridor.lanes = 2;
            corridor.gantries.truncate(2);
            for (n, gantry) in (1..).zip(&mut corridor.gantries) {
                gantry.speed = vec![DeviceId::new(format!("speed{n}"))];
                let lane = |of| DeviceId::new(format!("lane{n}{of}"));
                gantry.lanes = [(1, lane("")), (2, lane("b"))].into();
                gantry.message = Some(DeviceId::new(format!("msg{n}")));
            }
            corridor.stations = [("det1".into(), 750), ("det2".into(), 1_000)].into();
        }
        Self::on_road(road, 500, field_links)
    }

    /// Puts these signs on the network, where every field processor can drive them (ADR 0022). The others
    /// stay wired to theirs.
    pub fn on_the_network(mut self, networked: impl Fn(&DeviceId) -> bool) -> Self {
        let all = self.fields.values().flat_map(BTreeMap::keys);
        let all: BTreeSet<_> = all.filter(|id| networked(id)).cloned().collect();
        for (field, own) in &self.fields {
            let others = all.iter().filter(|id| !own.contains_key(*id));
            self.guests.insert(field.clone(), others.cloned().collect());
        }
        self
    }

    /// Adds a canary for probes, on a field processor of its own (spec 013).
    pub fn with_canary(mut self) -> Self {
        let canary = DeviceId::new("canary");
        let config = DeviceConfig {
            kind: DeviceKind::Message,
            default: Value::Text(String::new()).into(),
            fallback: None,
        };
        let field = FieldProcessorId::new("fp-canary");
        self.fields.insert(field, [(canary.clone(), config)].into());
        self.road.canary = Some(canary);
        self
    }

    /// The road of [`fixture::road`], with a field processor for every kilometre.
    pub fn corridor(field_links: LinkProfile) -> Self {
        Self::on_road(fixture::road(), 1_000, field_links)
    }

    /// A field processor for every so many metres of a road.
    pub(crate) fn on_road(road: RoadModel, metres_each: u32, field_links: LinkProfile) -> Self {
        let mut fields: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for (position, device, config) in devices_of(&road) {
            let field = FieldProcessorId::new(format!("fp{}", position.div_ceil(metres_each)));
            fields.entry(field).or_default().insert(device, config);
        }
        let mut stations: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (station, position) in road.corridors.values().flat_map(|c| &c.stations) {
            // At the end of the road there is a station after the last field processor.
            let nearest = position.div_ceil(metres_each).min(fields.len() as u32);
            let field = FieldProcessorId::new(format!("fp{nearest}"));
            stations.entry(field).or_default().insert(station.clone());
        }
        Self {
            // 24 December 2026, so that a wrong unit or a zero time stands out in a trace.
            start: Timestamp::from_millis(1_798_070_400_000),
            field_links,
            wan: LinkProfile::steady(10),
            lan: LinkProfile::steady(1),
            etcd_leader: "a1".into(),
            fields,
            stations,
            road,
            mix: None,
            new_cabinets: false,
            algorithm_timeout: ALGORITHM_HOLD,
            claim_hold: CLAIM_HOLD,
            plan_timeout: PLAN_TIMEOUT,
            guests: BTreeMap::new(),
            most: MOST_DEVICES,
            hold: HoldTimes::default(),
            shadow_steps: 0,
        }
    }
}

/// What a message is, which on the real bus is given by its subject.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Channel {
    CoreToGateway,
    GatewayToField,
    FieldToGateway,
    GatewayToCore,
    ReportToGateway,
    ReportToCore,
    TelemetryToGateway,
    TelemetryToCore,
    OrderToGateway,
    OrderToManager,
    MachineToGateway,
    MachineToCore,
    AnswerToGateway,
    AnswerToCore,
    HoldToGateway,
    HoldToCore,
    SignsToGateway,
    SignsToCore,
    HeldToGateway,
    HeldToField,
    Peer,
    Alarms,
}

impl Channel {
    /// The message that travels on it.
    fn message(self) -> &'static str {
        match self {
            Self::CoreToGateway | Self::GatewayToField => ".caudalis.field.v1.Command",
            Self::FieldToGateway | Self::GatewayToCore => ".caudalis.field.v1.CommandAck",
            Self::ReportToGateway | Self::ReportToCore => ".caudalis.field.v1.StateReport",
            Self::TelemetryToGateway | Self::TelemetryToCore => ".caudalis.field.v1.Telemetry",
            Self::OrderToGateway | Self::OrderToManager => ".caudalis.manage.v1.FieldOrder",
            Self::MachineToGateway | Self::MachineToCore => ".caudalis.manage.v1.MachineReport",
            Self::AnswerToGateway | Self::AnswerToCore => ".caudalis.manage.v1.FieldOrderAnswer",
            Self::HoldToGateway | Self::HoldToCore => ".caudalis.share.v1.HoldRequest",
            Self::SignsToGateway | Self::SignsToCore => ".caudalis.sign.v1.FieldSigns",
            Self::HeldToGateway | Self::HeldToField => ".caudalis.share.v1.HoldAnswer",
            Self::Peer => ".caudalis.log.v1.PeerMessage",
            Self::Alarms => ".caudalis.alarm.v1.AlarmNotes",
        }
    }
}

/// What travels on the network. Our own messages are bytes, as on the real bus. The lease
/// store's are not ours to encode: a real one uses etcd's protocol.
#[derive(Clone)]
enum Payload {
    Bus(Channel, Bytes),
    StoreRequest(StoreRequest),
    StoreReply(StoreReply),
}

struct Packet {
    from: Endpoint,
    to: Endpoint,
    payload: Payload,
}

type Script = Box<dyn FnOnce(&mut World)>;

enum Task {
    Deliver(Packet),
    Script(Script),
    Tick,
}

struct SiteNode {
    clock: NodeClock,
    /// etcd members to ask, nearest first.
    endpoints: Vec<Endpoint>,
    core: SiteCore<SimLogDisk>,
    gateway: Gateway,
    /// How much of the core's event log is in the history.
    logged: BTreeMap<u64, u64>,
    /// Whether it was ready, and what it knew, when last looked at.
    ready: bool,
    entities: BTreeSet<String>,
    /// How often to look at its entities again.
    look: u8,
}

pub(crate) struct FieldNode {
    clock: NodeClock,
    config: AgentConfig,
    signs: SimSigns,
    detectors: SimDetectors,
    stations: BTreeSet<DeviceId>,
    disk: SimDisk,
    crash_downtime: Duration,
    /// `None` while the agent is stopped.
    agent: Option<Agent<SimSigns, SimDisk>>,
    counter: Option<Stations<SimDetectors>>,
    /// The shared devices that it drove when last looked at, and the highest epoch it knew.
    held: BTreeSet<DeviceId>,
    epoch: u64,
    /// Whether the agent's disk was behind when last looked at.
    unsaved: bool,
    /// One per site.
    sessions: Vec<Session>,
    /// The machine itself, if somebody looks after it (spec 041).
    pub(crate) manager: Option<Manager<SimMachine>>,
    /// The machine is on. The agent may be stopped all the same.
    pub(crate) on: bool,
}

/// What a node has on its disk of the versions of the road (spec 011, A8).
#[derive(Clone, Debug, Default)]
struct Versions {
    course: Course,
    /// The way to signs that no version has any more and that somebody may still hold.
    kept: Routes,
    /// When it took the version that it runs.
    since: Timestamp,
}

/// How long a version is on trial. The simulator has none that stops the program.
const TRIAL: Duration = Duration::from_secs(5);

/// A simulated installation. One thread, one queue, one random generator: a run is a plain
/// function of its configuration, script and seed.
pub struct World {
    start: Timestamp,
    now: Timestamp,
    next_task: u64,
    tasks: BTreeMap<(Timestamp, u64), Task>,
    /// The run's only source of randomness.
    pub rng: Rng,
    /// The network, for a script to break.
    pub net: Network,
    history: History,
    /// What a node starts with if it has never run another version.
    road: RoadModel,
    /// The version of the road that each site is to run.
    assigned: BTreeMap<String, Source>,
    /// What a replica of the database says that has fallen behind, and the nodes that read it.
    replica: (BTreeMap<String, Source>, BTreeSet<Endpoint>),
    /// The road that each assignment brought, the first one with number 0.
    roads: Vec<RoadModel>,
    /// On each node's disk: the version it runs, and that of the other site.
    versions: BTreeMap<Endpoint, Versions>,
    mix: Option<Mix>,
    plan_timeout: Duration,
    hold: HoldTimes,
    shadow_steps: u64,
    /// Nodes whose queue protection has other settings.
    speed_rules: BTreeMap<Endpoint, SpeedRules>,
    etcd: EtcdCluster,
    last_grant: Option<Event>,
    routes: Routes,
    /// Machines that are off.
    down: BTreeSet<Endpoint>,
    /// Machines that are frozen, and until when.
    paused: BTreeMap<Endpoint, Timestamp>,
    /// Site nodes whose bus server has stopped.
    busless: BTreeSet<Endpoint>,
    /// Counts starts of each machine.
    boots: BTreeMap<Endpoint, u64>,
    /// How wrong the site nodes' clocks are, also while they are off.
    clocks: BTreeMap<Endpoint, NodeClock>,
    /// The disks with the event log.
    logs: BTreeMap<Endpoint, SimLogDisk>,
    /// Bad events, written by nobody in particular under epoch 0.
    injected: Vec<LogRecord>,
    /// Present while the machine is up.
    nodes: BTreeMap<Endpoint, SiteNode>,
    pub(crate) fields: BTreeMap<Endpoint, FieldNode>,
}

impl World {
    /// Builds the world and starts every service.
    pub fn new(config: WorldConfig, seed: u64) -> Self {
        let start = config.start;
        let mut routes = Routes::new();
        let mut fields = BTreeMap::new();
        let mut net = Network::new(config.field_links);
        let machines = || NODES.into_iter().chain([(WITNESS, WITNESS)]);
        for (a, site_a) in machines() {
            for (b, site_b) in machines().filter(|(b, _)| *b != a) {
                let link = if site_a == site_b {
                    config.lan
                } else {
                    config.wan
                };
                net.set_link(&a.into(), &b.into(), link);
            }
        }
        // The release before showed defaults from the start.
        let mix = config.mix;
        let new_cabinets = config.new_cabinets;
        let is_new = |field: &FieldProcessorId| {
            let release = mix.map(|mix| mix.release_of(&Endpoint::new(field.as_str())));
            new_cabinets && release != Some(Release::Previous)
        };
        let settled = config.fields.keys().filter(|field| !is_new(field));
        let settled: Vec<_> = settled.map(|f| Endpoint::new(f.as_str())).collect();
        let road = Road::default();
        let shared: BTreeSet<_> = config.guests.values().flatten().cloned().collect();
        let all: BTreeMap<_, _> = config.fields.values().flatten().collect();
        let all: BTreeMap<DeviceId, DeviceConfig> = all
            .into_iter()
            .map(|(id, device)| (id.clone(), device.clone()))
            .collect();
        for (field, mut devices) in config.fields {
            let stations = config.stations.get(&field).cloned().unwrap_or_default();
            for device in devices.keys().chain(&stations) {
                routes.insert(device.clone(), field.clone());
            }
            // They belong to another one, which is where the routes lead.
            let guests = config.guests.get(&field).into_iter().flatten();
            devices.extend(guests.filter_map(|id| Some((id.clone(), all.get(id)?.clone()))));
            let disk = if is_new(&field) {
                SimDisk::default()
            } else {
                SimDisk::settled(devices.keys())
            };
            let node = FieldNode {
                clock: NodeClock::default(),
                config: AgentConfig {
                    id: field.clone(),
                    shared: devices
                        .keys()
                        .filter(|id| shared.contains(*id))
                        .cloned()
                        .collect(),
                    most: config.most,
                    devices,
                    expiry_tolerance: Duration::ZERO,
                    algorithm_timeout: config.algorithm_timeout,
                    claim_hold: config.claim_hold,
                    snapshot_every: Duration::from_secs(5),
                },
                signs: SimSigns::on(&road),
                detectors: SimDetectors::default(),
                stations,
                disk,
                crash_downtime: Duration::ZERO,
                agent: None,
                counter: None,
                held: BTreeSet::new(),
                epoch: 0,
                unsaved: false,
                sessions: ["a", "b"]
                    .map(|site| Session::new(nodes_at(site), start))
                    .into(),
                manager: None,
                on: true,
            };
            fields.insert(Endpoint::new(field.as_str()), node);
        }
        let mut world = Self {
            start,
            now: start,
            next_task: 0,
            tasks: BTreeMap::new(),
            rng: Rng::new(seed),
            net,
            history: History {
                start,
                entries: Vec::new(),
            },
            road: config.road.clone(),
            assigned: BTreeMap::new(),
            replica: Default::default(),
            roads: vec![config.road],
            versions: BTreeMap::new(),
            mix: config.mix,
            plan_timeout: config.plan_timeout,
            hold: config.hold,
            shadow_steps: config.shadow_steps,
            speed_rules: BTreeMap::new(),
            etcd: EtcdCluster::new(
                machines().map(|(name, _)| name.into()).collect(),
                config.etcd_leader,
            ),
            last_grant: None,
            routes,
            down: BTreeSet::new(),
            paused: BTreeMap::new(),
            busless: BTreeSet::new(),
            boots: BTreeMap::new(),
            clocks: BTreeMap::from(NODES.map(|(node, _)| (node.into(), NodeClock::default()))),
            logs: BTreeMap::from(NODES.map(|(node, _)| (node.into(), SimLogDisk::default()))),
            injected: Vec::new(),
            nodes: BTreeMap::new(),
            fields,
        };
        world.record(Event::Road(world.road.clone()));
        let machines = NODES.map(|(node, _)| Endpoint::new(node)).into_iter();
        for machine in machines.chain(world.field_names()) {
            let release = world.release_of(&machine);
            if release != Release::Current {
                world.record(Event::Runs { machine, release });
            }
        }
        for (node, _) in NODES {
            world.start_node(&node.into());
        }
        for field in world.field_names() {
            if let Some(node) = world.fields.get(&field) {
                let config = node.config.clone();
                world.record(Event::Configured(config));
                if settled.contains(&field) {
                    let field = field.clone();
                    world.record(Event::RanBefore { field });
                }
            }
            world.start_agent(&field);
        }
        world.schedule(TICK, Task::Tick);
        world
    }

    /// Every field processor.
    pub fn field_names(&self) -> Vec<Endpoint> {
        self.fields.keys().cloned().collect()
    }

    /// Every device and what kind it is.
    pub fn devices(&self) -> Vec<(DeviceId, DeviceKind)> {
        let all = self.fields.values().flat_map(|f| &f.config.devices);
        let all: BTreeMap<_, _> = all.map(|(id, device)| (id, device.kind)).collect();
        all.into_iter()
            .map(|(id, kind)| (id.clone(), kind))
            .collect()
    }

    /// Runs a step of the script after a delay.
    pub fn after(&mut self, delay: Duration, script: impl FnOnce(&mut World) + 'static) {
        self.schedule(delay, Task::Script(Box::new(script)));
    }

    /// Runs until the given time has passed.
    pub fn run_for(&mut self, duration: Duration) {
        let end = self.now + duration;
        while let Some(entry) = self.tasks.first_entry() {
            if entry.key().0 > end {
                break;
            }
            let ((at, _), task) = entry.remove_entry();
            self.now = at;
            match task {
                Task::Deliver(packet) => self.deliver(packet),
                Task::Script(script) => script(self),
                Task::Tick => {
                    self.tick();
                    self.schedule(TICK, Task::Tick);
                }
            }
        }
        self.now = end;
    }

    /// Ends the run and returns its history, closing with what the core believes.
    pub fn finish(mut self) -> History {
        let desks: Vec<_> = self
            .nodes
            .values()
            .filter_map(|n| n.core.commander().desk().cloned())
            .collect();
        for desk in desks {
            self.settle(&desk);
        }
        let nodes = self.nodes.iter();
        let counts: Vec<_> = nodes
            .map(|(node, n)| (node.clone(), n.core.shadow_counts(n.core.release())))
            .collect();
        for (node, counts) in counts {
            self.record(Event::Compared { node, counts });
        }
        self.history
    }

    /// An operator commands one device from a console, which asks each node in turn until
    /// one is in control. Returns false if none is.
    pub fn operator_command(&mut self, device: &DeviceId, value: OutputValue) -> bool {
        NODES
            .iter()
            .any(|(node, _)| self.command_from(&(*node).into(), device, value.clone()))
    }

    /// An operator asks one particular node. If the node is frozen the request waits there.
    /// Returns false if the node did not issue the command now.
    pub fn command_from(&mut self, node: &Endpoint, device: &DeviceId, value: OutputValue) -> bool {
        if let Some(until) = self.paused.get(node) {
            let (node, device) = (node.clone(), device.clone());
            let wait = until.since(self.now);
            self.after(wait, move |world| {
                world.command_from(&node, &device, value);
            });
            return false;
        }
        self.issue(node, |core, now| core.command(now, device, Some(value)))
    }

    /// An operator gives a device back. Returns false if no node is in control.
    pub fn operator_release(&mut self, device: &DeviceId) -> bool {
        self.controller()
            .is_some_and(|node| self.issue(&node, |core, now| core.command(now, device, None)))
    }

    /// A control algorithm on the active node sets or releases a device. Returns false if no
    /// node is in control.
    pub fn algorithm_command(&mut self, device: &DeviceId, value: Option<OutputValue>) -> bool {
        self.controller().is_some_and(|node| {
            self.issue(&node, |core, now| {
                core.algorithm_command(now, device, value)
            })
        })
    }

    fn issue<E>(
        &mut self,
        node: &Endpoint,
        order: impl FnOnce(&mut SiteCore<SimLogDisk>, Now) -> Result<Dispatch, E>,
    ) -> bool {
        let dispatch = self.ask(node, order).and_then(Result::ok);
        let issued = dispatch.is_some();
        self.dispatch(node, dispatch);
        issued
    }

    /// The probe of a site asks every node that its site can reach, as `caudalis-probe` does.
    /// Returns the node that took it.
    pub fn probe(&mut self, site: &str) -> Option<(Endpoint, CommandId)> {
        let beside = NODES.iter().filter(|(_, at)| *at == site);
        let beside: Vec<_> = beside.map(|(node, _)| Endpoint::new(*node)).collect();
        NODES.iter().find_map(|(node, _)| {
            let node = Endpoint::new(*node);
            if !beside.iter().any(|from| self.net.connected(from, &node)) {
                return None;
            }
            self.issue(&node, |core, now| core.probe(now))
                .then_some(())?;
            let desk = self.core(&node)?.commander().desk()?;
            Some((node, desk.probes().back()?.id.clone()))
        })
    }

    /// What a node knows of a probe.
    pub fn probed(&self, node: &Endpoint, id: &CommandId) -> Option<&Probe> {
        let desk = self.core(node)?.commander().desk()?;
        desk.probes().iter().find(|probe| probe.id == *id)
    }

    /// Calls a node's core, if the node runs.
    pub(crate) fn ask<R>(
        &mut self,
        node: &Endpoint,
        question: impl FnOnce(&mut SiteCore<SimLogDisk>, Now) -> R,
    ) -> Option<R> {
        if self.paused.contains_key(node) {
            return None;
        }
        let site_node = self.nodes.get_mut(node)?;
        let now = site_node.clock.now(self.start, self.now);
        let answer = question(&mut site_node.core, now);
        self.node_acted(node);
        Some(answer)
    }

    /// Hands commands to every gateway.
    fn dispatch(&mut self, node: &Endpoint, dispatches: impl IntoIterator<Item = Dispatch>) {
        for dispatch in dispatches {
            self.record(Event::Issued {
                node: node.clone(),
                command: dispatch.command.clone(),
            });
            for gateway in dispatch.gateways {
                let gateway = Endpoint::new(gateway.as_str());
                self.send(node, &gateway, Channel::CoreToGateway, &dispatch.command);
            }
        }
    }

    /// Does what an operator asks of a node, and sends the commands that come of it. `None` if the
    /// node is off or frozen.
    pub fn act<T>(
        &mut self,
        node: &Endpoint,
        action: impl FnOnce(&mut SiteCore<SimLogDisk>, Now) -> (T, Vec<Dispatch>),
    ) -> Option<T> {
        let (answer, dispatches) = self.ask(node, action)?;
        self.dispatch(node, dispatches);
        Some(answer)
    }

    /// Takes the history so far, for a run that never ends. It cannot be checked any more.
    pub fn take_history(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.history.entries)
    }

    /// The node that is in control and not frozen.
    pub fn controller(&self) -> Option<Endpoint> {
        self.holder().filter(|node| !self.paused.contains_key(node))
    }

    /// Tells a node about an incident. Returns its proposal.
    pub fn propose(
        &mut self,
        node: &Endpoint,
        incident: Incident,
    ) -> Result<(ProposalId, Proposal), ProposeError> {
        let answer = self.ask(node, |core, now| {
            let (id, proposal) = core.propose(now, incident)?;
            Ok((id, proposal.clone()))
        });
        answer.unwrap_or(Err(ProposeError::NotReady))
    }

    /// The same with changes that an operator wants (spec 034).
    pub fn propose_changed(
        &mut self,
        node: &Endpoint,
        incident: Incident,
        changes: Changes,
    ) -> Result<(ProposalId, Proposal), ProposeError> {
        let answer = self.ask(node, |core, now| {
            let (id, proposal) = core.propose_changed(now, incident, changes)?;
            Ok((id, proposal.clone()))
        });
        answer.unwrap_or(Err(ProposeError::NotReady))
    }

    /// An operator closes an incident at a node.
    pub fn close_incident(&mut self, node: &Endpoint, id: &IncidentId) -> Result<(), ClearError> {
        let answer = self.ask(node, |core, now| core.close_incident(now, id));
        answer.unwrap_or(Err(NotInControl.into()))
    }

    /// An operator tells the node in control to hand over to a site.
    pub fn hand_over(&mut self, to: &str) -> Result<(), HandoverError> {
        self.hand_over_because(to, None).map(|_| ())
    }

    /// The same, with a reason to override the gate.
    pub fn hand_over_because(
        &mut self,
        to: &str,
        reason: Option<&str>,
    ) -> Result<Option<Overridden>, HandoverError> {
        let node = self.controller().ok_or(NotInControl)?;
        let to = SiteId::new(to);
        let answer = self.ask(&node, |core, now| core.hand_over(now.uptime, &to, reason));
        let overridden = answer.unwrap_or(Err(NotInControl.into()))?;
        self.record(Event::HandingOver { node, to });
        Ok(overridden)
    }

    /// Makes a node's projection lose an entity, as a damaged database might.
    pub fn damage(&mut self, node: &Endpoint, entity: &str) {
        let lost = self.ask(node, |core, _| {
            core.replica_mut().projection_mut().damage(entity)
        });
        if lost == Some(true) {
            self.record(Event::Damaged {
                node: node.clone(),
                entity: entity.to_owned(),
            });
        }
    }

    /// Puts a bad event into the log at one node, as another node with a bug might. It
    /// spreads from there.
    pub fn inject(&mut self, node: &Endpoint, event: Vec<u8>) {
        let index = self.injected.len() as u64 + 1;
        let record = LogRecord {
            id: Some(EventId { epoch: 0, index }.into()),
            event: event.into(),
        };
        self.injected.push(record.clone());
        self.record(Event::Injected { record });
        let from = NODES.iter().find(|(name, _)| *name != node.as_str());
        let message = PeerMessage {
            node_id: from.map(|(name, _)| (*name).to_owned()).unwrap_or_default(),
            body: Some(Body::Records(Records {
                records: self.injected.clone(),
            })),
        };
        self.ask(node, |core, now| core.on_peer(now.uptime, &message));
    }

    /// Gives a site node a release that deadly events do not harm.
    pub fn set_immune(&mut self, node: &Endpoint) {
        if let Some(disk) = self.logs.get(node) {
            disk.set_immune();
        }
    }

    /// Makes the disk with a site node's event log refuse every write, or work again.
    pub fn set_log_disk_full(&mut self, node: &Endpoint, full: bool) {
        if let Some(disk) = self.logs.get(node) {
            disk.set_full(full);
            let state = if full { "full" } else { "has room" };
            self.note(format!("{node} disk {state}"));
        }
    }

    /// An operator confirms a proposal at the node that made it, and may accept its conflicts and
    /// override its warnings.
    pub fn confirm(
        &mut self,
        node: &Endpoint,
        proposal: ProposalId,
        accept: bool,
    ) -> Result<PlanId, ConfirmError> {
        let answer = self.ask(node, |core, now| match accept {
            true => core.confirm_anyway(now, proposal, true, "simulated"),
            false => core.confirm(now, proposal, false),
        });
        let (plan, commands) = answer.unwrap_or(Err(NotInControl.into()))?;
        self.record(Event::Confirmed {
            node: node.clone(),
            plan: plan.clone(),
        });
        let changed = self.core(node).and_then(|core| core.changes_of(&plan));
        if let Some(before) = changed.and_then(|(_, changes)| changes.replaces.clone()) {
            let plan = plan.clone();
            self.record(Event::Replaces { plan, before });
        }
        self.dispatch(node, commands);
        Ok(plan)
    }

    /// An operator clears a plan at the node in control.
    pub fn clear_plan(&mut self, plan: &PlanId) -> Result<(), ClearError> {
        let node = self.controller().ok_or(NotInControl)?;
        let answer = self.ask(&node, |core, now| core.clear(now, plan));
        let commands = answer.unwrap_or(Err(NotInControl.into()))?;
        self.record(Event::Cleared {
            node: node.clone(),
            plan: plan.clone(),
        });
        self.dispatch(&node, commands);
        Ok(())
    }

    /// The plans that a node believes are in force.
    pub fn active_plans(&mut self, node: &Endpoint) -> Vec<PlanId> {
        let plans = self.ask(node, |core, now| core.active_plans(now.uptime));
        plans.into_iter().flatten().map(|(id, _)| id).collect()
    }

    /// The core of a node that is up, to look at.
    pub fn core(&self, node: &Endpoint) -> Option<&SiteCore<SimLogDisk>> {
        self.nodes.get(node).map(|n| &n.core)
    }

    /// Gives both sites a new road model.
    pub fn load_road(&mut self, road: RoadModel) {
        self.record(Event::Road(road.clone()));
        for site in ["a", "b"] {
            self.assign_road(site, road.clone());
        }
    }

    /// Gives one site a version of the road model. Its nodes take it with their next tick, unless
    /// it is staged and the site is in control (spec 011, A9).
    pub fn assign_road(&mut self, site: &str, road: RoadModel) {
        self.note(format!("site {site} is to run road {}", road.version));
        let source = Source {
            serial: self.roads.len() as u64,
            version: road.version,
        };
        self.roads.push(road);
        self.assigned.insert(site.to_owned(), source);
    }

    /// From now on the replica of the database is as the database is now, and stays so.
    pub fn stop_replication(&mut self) {
        self.replica.0 = self.assigned.clone();
    }

    /// Has a node read the replica, or the database itself.
    pub fn read_replica(&mut self, node: &Endpoint, replica: bool) {
        if replica {
            self.replica.1.insert(node.clone());
        } else {
            self.replica.1.remove(node);
        }
    }

    /// Whether a node knows the way to a device.
    pub fn reaches(&self, node: &Endpoint, device: &DeviceId) -> bool {
        let node = self.nodes.get(node);
        node.is_some_and(|node| node.gateway.routes().contains_key(device))
    }

    /// The road that every node started with.
    pub fn first_road(&self) -> &RoadModel {
        &self.road
    }

    /// The routes to the devices of every version that a node knows, without those that it only
    /// keeps. A device that never was on any road keeps its own.
    fn routes_of(&self, course: &Course) -> Routes {
        fn has(road: &RoadModel, device: &DeviceId) -> bool {
            let mut corridors = road.corridors.values();
            road.signs().any(|sign| sign == device)
                || corridors.any(|c| c.stations.contains_key(device))
        }
        let sources = course.sources();
        let roads: Vec<_> = sources.iter().map(|s| self.road_of(*s)).collect();
        let mut routes = self.routes.clone();
        let there = |id: &DeviceId| roads.iter().any(|r| has(r, id)) || !has(&self.road, id);
        routes.retain(|id, _| there(id));
        routes
    }

    fn road_of(&self, source: Source) -> &RoadModel {
        &self.roads[source.serial as usize]
    }

    /// What a node has on its disk.
    fn versions_at(&self, node: &Endpoint) -> Versions {
        self.versions.get(node).cloned().unwrap_or_default()
    }

    /// Has a node take what the database says, as its program does (`noded::Follower`), but
    /// nothing is ever refused.
    fn take_road(&mut self, name: &Endpoint, site: &str) {
        if !self.nodes.contains_key(name) {
            return;
        }
        let other = if site == "a" { "b" } else { "a" };
        let database = match self.replica.1.contains(name) {
            true => &self.replica.0,
            false => &self.assigned,
        };
        let at = |site: &str| database.get(site).copied().unwrap_or_default();
        let told = Setting {
            ours: at(site),
            other: at(other),
        };
        let mut now = self.versions_at(name);
        let before = now.course;
        now.course.hear(told);
        let may = self.ask(name, |core, _| core.may_take_staged());
        // A node that is frozen does nothing.
        let Some(may) = may else { return };
        now.course = now.course.next(|_| false, may).0;
        let course = now.course;
        // Once a second is soon enough to forget something.
        let look = !now.kept.is_empty() && self.now.as_millis().is_multiple_of(1_000);
        if course.now != before.now {
            now.since = self.now;
        }
        if course != before || look {
            let mut routes = self.routes_of(&course);
            let signs = self.road.signs().cloned().collect();
            let mut old = self.routes_of(&before);
            old.extend(now.kept.clone());
            now.kept = to_keep(&old, &routes, &signs);
            let kept: Vec<_> = now.kept.keys().cloned().collect();
            let known = course.known;
            let assigned = [(site, known.ours.serial), (other, known.other.serial)];
            let assigned = assigned.map(|(site, serial)| (site.into(), serial)).into();
            let free = self.ask(name, move |core, now| {
                let kept = kept.iter().map(|sign| (sign, false));
                core.let_go(now.uptime, kept, &assigned)
            });
            let free = free.unwrap_or_default();
            now.kept.retain(|sign, _| !free.contains(sign));
            routes.extend(now.kept.clone());
            if let Some(node) = self.nodes.get_mut(name) {
                node.core.set_homes(routes.clone());
                node.gateway.load(routes);
            }
        }
        if course.now.ours.version != before.now.ours.version {
            let road = self.road_of(course.now.ours).clone();
            self.note(format!("{name} runs road {}", road.version));
            self.ask(name, move |core, _| core.load_road(road));
        }
        let roads = course.sources().into_iter().map(|s| self.road_of(s));
        let source = RoadSource {
            waits: false,
            assignment: course.now.ours.serial,
            version: course.now.ours.version,
            other_site: course.known.other.version,
            settled: self.now.since(now.since) >= TRIAL,
            kept: now.kept.keys().cloned().collect(),
            signs: Some(roads.flat_map(RoadModel::signs).cloned().collect()),
            missed: None,
        };
        self.versions.insert(name.clone(), now);
        self.ask(name, move |core, _| core.tell_road(source));
    }

    /// The signs that a plan or an operator has set and that the node in control cannot reach
    /// (spec 011, A8). Not those of a version that the node has not heard of, because it reads a
    /// server of the database that lags behind. Another node may set them, which is a known gap.
    fn look_for_lost_signs(&mut self) {
        let Some(node) = self.controller() else {
            return;
        };
        let Some(site_node) = self.nodes.get(&node) else {
            return;
        };
        let routes = site_node.gateway.routes();
        let known = self.versions_at(&node).course.known;
        let news = self.assigned.values();
        let news = news.filter(|source| ![known.ours, known.other].contains(source));
        let news: BTreeSet<_> = news.flat_map(|s| self.road_of(*s).signs()).collect();
        let held = |sign: &&DeviceId| {
            let field = self
                .field_of(sign)
                .and_then(|field| self.fields.get(&field));
            let agent = field.and_then(|field| field.agent.as_ref());
            let slots = agent.and_then(|agent| agent.slots(sign.as_str()));
            slots.is_some_and(|slots| slots.operator.is_some() || !slots.plans.is_empty())
        };
        let lost: Vec<_> = self
            .road
            .signs()
            .filter(|sign| !routes.contains_key(*sign) && !news.contains(sign))
            .filter(held)
            .cloned()
            .collect();
        for device in lost {
            self.record(Event::OutOfReach {
                node: node.clone(),
                device,
            });
        }
    }

    /// Somebody at the cabinet sets a device, or gives it back.
    pub fn set_maintenance(&mut self, device: &DeviceId, value: Option<OutputValue>) {
        let Some(field) = self.field_of(device) else {
            return;
        };
        let agent = self.fields.get_mut(&field).and_then(|f| f.agent.as_mut());
        let Some(agent) = agent else { return };
        use caudalis_fp_agent::ControllerRejection::Refused;
        use caudalis_fp_agent::MaintenanceError::{Controller, Store, Unsuitable};
        let nothing_changed = match agent.set_maintenance(device, value.clone()) {
            Err(Store(_) | Unsuitable) => true,
            Err(Controller(Refused(_))) => value.is_some(),
            _ => false,
        };
        if !nothing_changed {
            self.record(Event::Maintenance {
                device: device.clone(),
                value,
            });
        }
        self.agent_acted(&field);
    }

    /// Has a driver show everything on the signs of each field processor. For the demonstration.
    pub fn drive_through(
        &mut self,
        mut driver: impl FnMut(
            &FieldProcessorId,
            &BTreeMap<DeviceId, DeviceConfig>,
        ) -> Box<dyn SignDriver>,
    ) {
        for field in self.fields.values() {
            let driver = driver(&field.config.id, &field.config.devices);
            field.signs.drive_through(driver);
        }
    }

    /// Whether a field processor runs, and this service on it.
    pub fn runs_service(&self, field: &Endpoint, service: &str) -> bool {
        let field = self.fields.get(field).filter(|field| field.on);
        let manager = field.and_then(|field| field.manager.as_ref());
        manager.is_some_and(|manager| manager.machine().runs(service))
    }

    /// Has the stations of each field processor be read through something else. For the demonstration.
    pub fn measure_through(
        &mut self,
        mut detectors: impl FnMut(&FieldProcessorId, &BTreeSet<DeviceId>) -> Box<dyn Detectors>,
    ) {
        for field in self.fields.values() {
            let detectors = detectors(&field.config.id, &field.stations);
            field.detectors.measure_through(detectors);
        }
    }

    /// Takes away the way of one field processor to a sign, or gives it back.
    pub fn cut_off_sign(&mut self, field: &Endpoint, device: &DeviceId, cut: bool) {
        if let Some(node) = self.fields.get(field) {
            node.signs.cut_off(device, cut);
            self.note(format!("{field} has no way to {device}: {cut}"));
        }
    }

    /// Makes a sign controller refuse every new frame, or stop refusing.
    pub fn block_sign(&mut self, device: &DeviceId, blocked: bool) {
        if let Some(field) = self.field_of(device).and_then(|f| self.fields.get(&f)) {
            field.signs.block(device, blocked);
            self.note(format!("{device} blocked: {blocked}"));
        }
    }

    /// Every detector station.
    pub fn stations(&self) -> Vec<DeviceId> {
        let all = self.fields.values().flat_map(|f| &f.stations);
        all.cloned().collect()
    }

    /// The field processor that a detector station is wired to.
    pub fn field_of_station(&self, station: &DeviceId) -> Option<Endpoint> {
        let mut fields = self.fields.iter();
        let field = fields.find(|(_, field)| field.stations.contains(station));
        field.map(|(name, _)| name.clone())
    }

    /// Sets the traffic at a detector station. `None` if it has failed.
    pub fn set_traffic(&mut self, station: &DeviceId, traffic: Option<Reading>) {
        let mut fields = self.fields.values();
        if let Some(field) = fields.find(|f| f.stations.contains(station)) {
            field.detectors.set(station, traffic);
            self.note(format!("traffic at {station}: {traffic:?}"));
        }
    }

    /// Gives a site node a release with other settings for queue protection. Call it while
    /// the node is off.
    pub fn set_speed_rules(&mut self, node: &Endpoint, rules: SpeedRules) {
        self.speed_rules.insert(node.clone(), rules);
        self.record(Event::OtherRules { node: node.clone() });
    }

    /// Makes a sign fail, or repairs it.
    pub fn set_dark(&mut self, device: &DeviceId, dark: bool) {
        if let Some(field) = self.field_of(device).and_then(|f| self.fields.get(&f)) {
            field.signs.set_dark(device, dark);
            self.record(Event::Dark {
                device: device.clone(),
                dark,
            });
        }
    }

    /// The field processor that drives a device, or the one that it belongs to if none does.
    pub fn field_of(&self, device: &DeviceId) -> Option<Endpoint> {
        let mut fields = self.fields.iter();
        let holds = |node: &FieldNode| node.agent.as_ref().is_some_and(|a| a.holds(device));
        let holder = fields.find(|(_, node)| holds(node)).map(|(name, _)| name);
        let home = || Endpoint::new(self.routes.get(device).map_or("", |home| home.as_str()));
        let field = holder.cloned().unwrap_or_else(home);
        self.fields.contains_key(&field).then_some(field)
    }

    /// The field processor that each device belongs to.
    pub fn homes(&self) -> &Routes {
        &self.routes
    }

    /// Whether a field processor drives a device at this moment.
    pub fn drives(&self, field: &Endpoint, device: &DeviceId) -> bool {
        let agent = self.fields.get(field).and_then(|node| node.agent.as_ref());
        agent.is_some_and(|agent| agent.holds(device))
    }

    /// The devices that several field processors could drive.
    fn shared(&self) -> BTreeSet<DeviceId> {
        let shared = self.fields.values().flat_map(|node| &node.config.shared);
        shared.cloned().collect()
    }

    /// Records what every node knows about every device, for the checker to compare with the
    /// signs. For use when all has been quiet for a while.
    pub fn record_knowledge(&mut self) {
        let mut known = Vec::new();
        if let Some(node) = self.controller()
            && let Some(site_node) = self.nodes.get(&node)
        {
            let left = |sign: &&DeviceId| !site_node.core.may_set(sign);
            let left = self.road.signs().filter(left).cloned();
            known.extend(left.map(|device| Event::OffRoad {
                node: node.clone(),
                device,
            }));
        }
        for device in self.shared() {
            let mut fields = self.fields.keys();
            let holder = fields.find(|field| self.drives(field, &device)).cloned();
            known.push(Event::Shared { device, holder });
        }
        for (node, site_node) in &self.nodes {
            let projection = site_node.core.projection();
            known.push(Event::Entities {
                node: node.clone(),
                live: owned(projection.entities().0),
            });
            known.push(Event::Projected {
                node: node.clone(),
                hashes: projection.hashes(),
            });
            let routes = site_node.gateway.routes();
            let mut devices = self.devices();
            // A sign that is on neither site's road any more is nobody's business, and the
            // gateway drops what is said about it.
            devices.retain(|(device, _)| routes.contains_key(device));
            for (device, _) in devices {
                let report = site_node.core.live().device(&device);
                known.push(Event::Known {
                    node: node.clone(),
                    value: report.and_then(|r| r.output.clone()),
                    plans: report
                        .and_then(|r| r.slots.as_ref())
                        .into_iter()
                        .flat_map(|slots| &slots.plans)
                        // One of the release before does not see what the claim is.
                        .filter(|plan| {
                            let value = plan.value.as_ref();
                            value.is_some_and(|v| v.value.is_some() && !v.is_blank())
                        })
                        .filter_map(|plan| plan.claim.as_ref())
                        .map(|claim| PlanId::new(&claim.plan_id))
                        .collect(),
                    device,
                });
            }
        }
        for event in known {
            self.record(event);
        }
    }

    /// Sends a command to one node's gateway exactly as given, as a faulty core might.
    pub fn send_from_core(&mut self, node: &Endpoint, command: &Command) {
        self.send(node, node, Channel::CoreToGateway, command);
    }

    /// The node that has authority at this moment.
    pub fn holder(&self) -> Option<Endpoint> {
        let has_authority = |node: &SiteNode| {
            let clock = node.clock.uptime(self.start, self.now);
            node.core.commander().authority(clock).is_some()
        };
        self.nodes
            .iter()
            .find(|(_, n)| has_authority(n))
            .map(|(name, _)| name.clone())
    }

    /// Somebody replaces the lease store by an empty one, which takes a while.
    pub fn lose_lease_store(&mut self, downtime: Duration) {
        self.etcd.replace(self.etcd_uptime() + downtime);
        self.note("etcd has lost everything");
    }

    /// Switches a machine off. Its etcd member goes with it.
    pub fn crash_node(&mut self, node: &Endpoint) {
        if self.down.insert(node.clone()) {
            self.nodes.remove(node);
            self.paused.remove(node);
            self.record(Event::NodeDown {
                node: node.clone(),
                killed_by: None,
            });
        }
    }

    /// Switches a machine on. It remembers nothing but its etcd data.
    pub fn start_node(&mut self, node: &Endpoint) {
        self.down.remove(node);
        let boot = self.boots.entry(node.clone()).or_default();
        *boot += 1;
        self.record(Event::NodeUp { node: node.clone() });
        let Some((_, site)) = NODES.into_iter().find(|(name, _)| *name == node.as_str()) else {
            return;
        };
        // A restart does not mend the machine's clock.
        let clock = self.clocks.get(node).copied().unwrap_or_default();
        // Its own member, its peer's, the witness, then the other site.
        let mut endpoints = vec![node.clone()];
        endpoints.extend(nodes_at(site).into_iter().filter(|n| n != node));
        endpoints.push(WITNESS.into());
        endpoints.extend(nodes_at(if site == "a" { "b" } else { "a" }));
        let Some(core) = self.new_core(node, site, clock, endpoints.len()) else {
            return;
        };
        let versions = self.versions_at(node);
        let mut routes = self.routes_of(&versions.course);
        routes.extend(versions.kept);
        let gateway = Gateway::new(routes);
        let site_node = SiteNode {
            clock,
            endpoints,
            core,
            gateway,
            logged: BTreeMap::new(),
            ready: false,
            entities: BTreeSet::new(),
            look: 0,
        };
        self.nodes.insert(node.clone(), site_node);
        self.node_acted(node);
    }

    /// A core process that has just started.
    fn new_core(
        &mut self,
        node: &Endpoint,
        site: &str,
        clock: NodeClock,
        members: usize,
    ) -> Option<SiteCore<SimLogDisk>> {
        let now = clock.uptime(self.start, self.now);
        let config = LeaseConfig::new(
            Scope("network".into()),
            node.as_str().into(),
            site.into(),
            members,
        );
        let lease = LeaseManager::new(config, self.rng.bits(), now);
        let gateways = NODES.iter().map(|(name, _)| (*name).into()).collect();
        let peers = NODES.iter().filter(|(name, _)| *name != node.as_str());
        let peers = peers.map(|(name, site)| ((*name).into(), (*site).into()));
        let config = ReplicaConfig::new(node.as_str().into(), peers.collect());
        let disk = self.logs.get(node)?.clone();
        let replica = Replica::start(config, disk, self.rng.bits(), now).ok()?;
        let mut core = SiteCore::new(
            SiteConfig {
                hold: self.hold,
                plan_timeout: self.plan_timeout,
                shadow_steps: self.shadow_steps,
                speed_rules: self.speed_rules.get(node).cloned().unwrap_or_default(),
                ..SiteConfig::default()
            },
            Commander::new(lease, gateways, DEFAULT_VALIDITY),
            replica,
            PlanState {
                road: self.road_of(self.versions_at(node).course.now.ours).clone(),
                ..PlanState::default()
            },
        );
        let versions = self.versions_at(node);
        let mut homes = self.routes_of(&versions.course);
        homes.extend(versions.kept);
        core.set_homes(homes);
        Some(core)
    }

    /// Records and sends what followed from a call to a core. If an event killed it, it
    /// starts again at once.
    fn node_acted(&mut self, name: &Endpoint) {
        let Some(node) = self.nodes.get_mut(name) else {
            return;
        };
        let disk = self.logs.get(name);
        // Reading a deadly event kills however it came into the picture, counted or not.
        let projection = node.core.projection();
        let read = projection.is_deleted(DEADLY_ENTITY) && !disk.is_some_and(SimLogDisk::immune);
        let killer = self.injected.iter().find(|r| read && deadly(r));
        let killer = killer.map(LogRecord::event_id);
        let killer = disk.and_then(SimLogDisk::take_killer).or(killer);
        if let Some(event) = killer {
            let (clock, members) = (node.clock, node.endpoints.len());
            self.record(Event::NodeDown {
                node: name.clone(),
                killed_by: Some(event),
            });
            self.record(Event::NodeUp { node: name.clone() });
            let site = NODES.iter().find(|(node, _)| *node == name.as_str());
            let site = site.map_or("", |(_, site)| *site);
            let core = self.new_core(name, site, clock, members);
            if let Some(node) = self.nodes.get_mut(name)
                && let Some(core) = core
            {
                node.core = core;
                node.logged.clear();
                (node.ready, node.look) = (false, 0);
                node.entities.clear();
            }
            return self.node_acted(name);
        }
        let mut events = Vec::new();
        for alarm in node.core.take_alarms() {
            if matches!(alarm, Alarm::Drift { .. }) {
                node.look = 3;
            }
            let node = name.clone();
            if let Alarm::PlanReplaced { before, .. } = &alarm {
                let (node, plan) = (node.clone(), before.clone());
                events.push(Event::Cleared { node, plan });
            }
            events.push(Event::Alarm { node, alarm });
        }
        for news in node.core.take_alarm_news() {
            let node = name.clone();
            events.push(Event::AlarmNews { node, news });
        }
        let replica = node.core.replica();
        for id in replica.extent().to_proto() {
            let from = node.logged.insert(id.epoch, id.index).unwrap_or_default();
            if from < id.index {
                node.look = 3;
            }
            for index in from + 1..=id.index {
                let epoch = id.epoch;
                let record = replica.event(EventId { epoch, index }).cloned();
                let node = name.clone();
                events.extend(record.map(|record| Event::Logged { node, record }));
            }
        }
        if node.ready != replica.ready() {
            node.ready = replica.ready();
            events.push(Event::Ready {
                node: name.clone(),
                ready: node.ready,
            });
        }
        let ended = node.core.take_ended();
        let messages = node.core.take_messages();
        let orders = node.core.take_orders();
        let answers = node.core.take_hold_answers();
        let uptime = node.clock.uptime(self.start, self.now);
        let notes = node.core.take_alarm_notes(uptime);
        for event in events {
            self.record(event);
        }
        for desk in ended {
            self.record(Event::TenureEnded { node: name.clone() });
            self.settle(&desk);
        }
        for (to, message) in messages {
            self.send(name, &to.as_str().into(), Channel::Peer, &message);
        }
        if let Some(notes) = notes {
            for (other, _) in NODES.iter().filter(|(other, _)| *other != name.as_str()) {
                self.send(name, &(*other).into(), Channel::Alarms, &notes);
            }
        }
        for answer in answers {
            for (gateway, _) in NODES {
                self.send(name, &gateway.into(), Channel::HeldToGateway, &answer);
            }
        }
        for order in orders {
            for (gateway, _) in NODES {
                self.send(name, &gateway.into(), Channel::OrderToGateway, &order);
            }
        }
    }

    /// Records which entities a node sees, if that has changed. It takes a tick or two for
    /// an event to get into the projection.
    fn look_at_entities(&mut self, name: &Endpoint) {
        let Some(node) = self.nodes.get_mut(name).filter(|node| node.look > 0) else {
            return;
        };
        node.look -= 1;
        let live = owned(node.core.projection().entities().0);
        if live != node.entities {
            node.entities.clone_from(&live);
            let node = name.clone();
            self.record(Event::Entities { node, live });
        }
    }

    /// Freezes a machine, as a hypervisor may when it removes a snapshot. Its clock runs on.
    pub fn pause_node(&mut self, node: &Endpoint, duration: Duration) {
        if self.down.contains(node) {
            return;
        }
        self.paused.insert(node.clone(), self.now + duration);
        self.note(format!("{node} is frozen for {duration:?}"));
        let node = node.clone();
        self.after(duration, move |world| {
            if world
                .paused
                .get(&node)
                .is_some_and(|until| *until <= world.now)
            {
                world.paused.remove(&node);
                world.note(format!("{node} runs again"));
            }
        });
    }

    /// Stops the bus server on a site node, or starts it again. The rest of the machine runs
    /// on.
    pub fn stop_bus(&mut self, node: &Endpoint, stopped: bool) {
        if stopped {
            self.busless.insert(node.clone());
        } else {
            self.busless.remove(node);
        }
        self.note(format!("{node} bus stopped: {stopped}"));
    }

    /// Cuts or repairs every link between two groups of machines.
    pub fn set_cut(&mut self, left: &[Endpoint], right: &[Endpoint], cut: bool) {
        for a in left {
            for b in right.iter().filter(|b| *b != a) {
                if cut {
                    self.net.cut(a, b)
                } else {
                    self.net.heal(a, b)
                }
            }
        }
        let what = if cut { "cut" } else { "healed" };
        self.note(format!("links {left:?} to {right:?} {what}"));
    }

    /// Sets how wrong a site node's clock is. Call it before the run starts.
    pub fn set_node_clock(&mut self, node: &Endpoint, clock: NodeClock) {
        self.clocks.insert(node.clone(), clock);
        if let Some(node) = self.nodes.get_mut(node) {
            node.clock = clock;
        }
    }

    /// Sets how wrong a field processor's clock is.
    pub fn set_field_clock(&mut self, field: &Endpoint, clock: NodeClock) {
        if let Some(node) = self.fields.get_mut(field) {
            node.clock = clock;
        }
    }

    /// Sets a machine's clock forward or back, as NTP or a person might.
    pub fn step_clock(&mut self, machine: &Endpoint, by_ms: i64) {
        if let Some(clock) = self.clocks.get_mut(machine) {
            clock.offset_ms += by_ms;
        }
        let node = self.nodes.get_mut(machine).map(|n| &mut n.clock);
        let field = self.fields.get_mut(machine).map(|f| &mut f.clock);
        if let Some(clock) = node.or(field) {
            clock.offset_ms += by_ms;
            self.note(format!("{machine} clock stepped by {by_ms} ms"));
        }
    }

    /// Makes every link carry every message, at an ordinary speed.
    pub fn mend_links(&mut self) {
        self.net.set_all(LinkProfile::steady(10));
        self.note("links are good");
    }

    /// Stops a field processor's agent. Its signs keep their frames.
    pub fn stop_field(&mut self, field: &Endpoint) {
        if let Some(node) = self.fields.get_mut(field) {
            node.on = false;
        }
        self.stop_agent(field);
    }

    /// Stops the program that drives the signs, on a machine that stays on.
    pub(crate) fn stop_agent(&mut self, field: &Endpoint) {
        if let Some(node) = self.fields.get_mut(field)
            && node.agent.take().is_some()
        {
            node.signs.disarm_crash();
            self.record_holdings(field, None);
            self.record(Event::Stopped {
                field: field.clone(),
                crashed: false,
            });
            self.close_sessions(field);
        }
    }

    /// Starts a stopped agent from its disk.
    pub fn start_field(&mut self, field: &Endpoint) {
        let now = self.now;
        if let Some(node) = self.fields.get_mut(field)
            && !std::mem::replace(&mut node.on, true)
            && let Some(manager) = &mut node.manager
        {
            // The program starts with the machine.
            let machine = manager.machine().restarted(now);
            node.manager = Some(Manager::new(
                node.config.id.clone(),
                manager.listed().to_vec(),
                machine,
            ));
        }
        if self.fields.get(field).is_some_and(|f| f.agent.is_none()) {
            self.record(Event::Starting {
                field: field.clone(),
            });
            self.start_agent(field);
        }
    }

    /// Makes an agent crash on the next command it accepts, after it has saved the command
    /// and before the sign changes. It starts again after `downtime`.
    pub fn crash_field_on_next_command(&mut self, field: &Endpoint, downtime: Duration) {
        if let Some(node) = self.fields.get_mut(field)
            && node.agent.is_some()
        {
            node.signs.arm_crash(node.disk.clone());
            node.crash_downtime = downtime;
        }
    }

    /// Makes a field processor's disk refuse every save, or work again.
    pub fn set_disk_full(&mut self, field: &Endpoint, full: bool) {
        if let Some(node) = self.fields.get(field) {
            node.disk.set_full(full);
            self.note(format!(
                "{field} disk {}",
                if full { "full" } else { "has room" }
            ));
        }
    }

    /// Sends a reply as if from a field processor, true or not.
    pub fn send_from_field(&mut self, field: &Endpoint, ack: &CommandAck) {
        for (node, _) in NODES {
            self.send(field, &node.into(), Channel::FieldToGateway, ack);
        }
    }

    /// What a sign shows now.
    pub fn showing(&self, device: &str) -> Option<OutputValue> {
        self.fields.values().find_map(|f| f.signs.showing(device))
    }

    /// The history so far.
    pub fn history(&self) -> &History {
        &self.history
    }

    /// Adds a remark to the trace.
    pub fn note(&mut self, text: impl Into<String>) {
        self.record(Event::Note(text.into()));
    }

    fn record(&mut self, event: Event) {
        self.history.record(self.now, event);
    }

    fn schedule(&mut self, delay: Duration, task: Task) {
        self.tasks.insert((self.now + delay, self.next_task), task);
        self.next_task += 1;
    }

    fn release_of(&self, machine: &Endpoint) -> Release {
        self.mix
            .map(|mix| mix.release_of(machine))
            .unwrap_or_default()
    }

    pub(crate) fn send(
        &mut self,
        from: &Endpoint,
        to: &Endpoint,
        channel: Channel,
        message: &impl Message,
    ) {
        let (sender, receiver) = (self.release_of(from), self.release_of(to));
        let mut bytes = message.encode_to_vec();
        if from != to && (sender, receiver) != (Release::Current, Release::Current) {
            bytes = translate(channel.message(), &bytes, sender, receiver);
        }
        let bytes = Bytes::from(bytes);
        self.transmit(from, to, Duration::ZERO, &Payload::Bus(channel, bytes));
    }

    /// Puts a message on the network after `delay`.
    fn transmit(&mut self, from: &Endpoint, to: &Endpoint, delay: Duration, payload: &Payload) {
        for latency in self.net.deliveries(&mut self.rng, from, to) {
            let packet = Packet {
                from: from.clone(),
                to: to.clone(),
                payload: payload.clone(),
            };
            self.schedule(delay + latency, Task::Deliver(packet));
        }
    }

    fn deliver(&mut self, packet: Packet) {
        if !self.net.connected(&packet.from, &packet.to) || self.down.contains(&packet.to) {
            return;
        }
        if let Some(until) = self.paused.get(&packet.to) {
            let wait = until.since(self.now);
            self.schedule(wait, Task::Deliver(packet));
            return;
        }
        let Packet { from, to, payload } = packet;
        let (channel, bytes) = match payload {
            // Everything for a node comes through its own server, and a gateway sends to a
            // field processor through it too.
            Payload::Bus(..) if self.busless.contains(&to) => return,
            Payload::Bus(
                Channel::GatewayToField | Channel::OrderToManager | Channel::HeldToField,
                _,
            ) if self.busless.contains(&from) => {
                return;
            }
            Payload::Bus(channel, bytes) => (channel, bytes),
            Payload::StoreRequest(request) => return self.store_request(&to, &from, &request),
            Payload::StoreReply(reply) => return self.store_reply(&to, &reply),
        };
        match channel {
            Channel::CoreToGateway | Channel::GatewayToField => match Command::decode(bytes) {
                Ok(command) if matches!(channel, Channel::CoreToGateway) => {
                    self.gateway_command(&to, &from, &command);
                }
                Ok(command) => self.field_command(&to, &from, &command),
                Err(error) => self.note(format!("undecodable command: {error}")),
            },
            Channel::FieldToGateway | Channel::GatewayToCore => match CommandAck::decode(bytes) {
                Ok(ack) if matches!(channel, Channel::FieldToGateway) => {
                    self.gateway_ack(&to, &from, &ack);
                }
                Ok(ack) => drop(self.ask(&to, |core, now| core.on_ack(now.uptime, &ack))),
                Err(error) => self.note(format!("undecodable reply: {error}")),
            },
            Channel::ReportToGateway | Channel::ReportToCore => match StateReport::decode(bytes) {
                Ok(report) if matches!(channel, Channel::ReportToGateway) => {
                    self.gateway_report(&to, &from, report);
                }
                Ok(report) => {
                    let Some(node) = self.nodes.get(&to) else {
                        return;
                    };
                    let report = node.gateway.filter_report(report);
                    self.ask(&to, |core, now| core.on_report(now.uptime, &report));
                }
                Err(error) => self.note(format!("undecodable report: {error}")),
            },
            Channel::TelemetryToGateway | Channel::TelemetryToCore => {
                match Telemetry::decode(bytes) {
                    Ok(telemetry) if matches!(channel, Channel::TelemetryToGateway) => {
                        self.gateway_telemetry(&to, &from, telemetry);
                    }
                    Ok(telemetry) => {
                        let Some(node) = self.nodes.get(&to) else {
                            return;
                        };
                        let telemetry = node.gateway.filter_telemetry(telemetry);
                        self.ask(&to, |core, now| core.on_telemetry(now, &telemetry));
                    }
                    Err(error) => self.note(format!("undecodable telemetry: {error}")),
                }
            }
            Channel::OrderToGateway
            | Channel::OrderToManager
            | Channel::MachineToGateway
            | Channel::MachineToCore
            | Channel::AnswerToGateway
            | Channel::AnswerToCore => {
                if let Err(error) = self.deliver_managing(channel, &from, &to, bytes) {
                    self.note(format!("undecodable message of a manager: {error}"));
                }
            }
            Channel::HoldToGateway
            | Channel::HoldToCore
            | Channel::SignsToGateway
            | Channel::SignsToCore
            | Channel::HeldToGateway
            | Channel::HeldToField => {
                if let Err(error) = self.deliver_holding(channel, &from, &to, bytes) {
                    self.note(format!("undecodable message about shared devices: {error}"));
                }
            }
            Channel::Peer => match PeerMessage::decode(bytes) {
                Ok(message) => {
                    self.ask(&to, |core, now| core.on_peer(now.uptime, &message));
                }
                Err(error) => self.note(format!("undecodable message: {error}")),
            },
            Channel::Alarms => match AlarmNotes::decode(bytes) {
                Ok(notes) => {
                    self.ask(&to, |core, now| core.on_alarm_notes(now, &notes));
                }
                Err(error) => self.note(format!("undecodable alarms: {error}")),
            },
        }
    }

    fn deliver_holding(
        &mut self,
        channel: Channel,
        from: &Endpoint,
        to: &Endpoint,
        bytes: Bytes,
    ) -> Result<(), DecodeError> {
        match channel {
            Channel::HoldToGateway => {
                let request = HoldRequest::decode(bytes)?;
                let Some(node) = self.nodes.get(to) else {
                    return Ok(());
                };
                let from = FieldProcessorId::new(from.as_str());
                let request = node.gateway.relay_hold(&from, request);
                for (core, _) in NODES {
                    self.send(to, &core.into(), Channel::HoldToCore, &request);
                }
            }
            Channel::HoldToCore => {
                let request = HoldRequest::decode(bytes)?;
                self.ask(to, |core, now| core.on_hold_request(now, &request));
            }
            Channel::SignsToGateway => {
                let signs = FieldSigns::decode(bytes)?;
                let Some(node) = self.nodes.get(to) else {
                    return Ok(());
                };
                let from = FieldProcessorId::new(from.as_str());
                let signs = node.gateway.relay_signs(&from, signs);
                for (core, _) in NODES {
                    self.send(to, &core.into(), Channel::SignsToCore, &signs);
                }
            }
            Channel::SignsToCore => {
                let signs = FieldSigns::decode(bytes)?;
                let Some(node) = self.nodes.get(to) else {
                    return Ok(());
                };
                let signs = node.gateway.filter_signs(signs);
                self.ask(to, |core, now| core.on_field_signs(now.uptime, signs));
            }
            Channel::HeldToGateway => {
                let answer = HoldAnswer::decode(bytes)?;
                let (start, now) = (self.start, self.now);
                let Some(node) = self.nodes.get_mut(to) else {
                    return Ok(());
                };
                let now = node.clock.uptime(start, now);
                if let Some(field) = node.gateway.on_held(now, &answer) {
                    let field = Endpoint::new(field.as_str());
                    self.send(to, &field, Channel::HeldToField, &answer);
                }
            }
            _ => {
                let answer = HoldAnswer::decode(bytes)?;
                self.field_holds(to, from, &answer);
            }
        }
        Ok(())
    }

    /// The node in control has told a field processor what it may drive.
    fn field_holds(&mut self, field: &Endpoint, gateway: &Endpoint, answer: &HoldAnswer) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        if !node.sessions.iter().any(|s| s.server() == Some(gateway)) {
            return;
        }
        let Some(agent) = &mut node.agent else { return };
        let clock = node.clock.uptime(self.start, self.now);
        agent.on_hold_answer(clock, answer);
        self.record_holdings(field, Some(answer));
        self.agent_acted(field);
    }

    /// Records which shared devices a field processor has taken or left since the last call.
    fn record_holdings(&mut self, field: &Endpoint, answer: Option<&HoldAnswer>) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        let agent = node.agent.as_ref();
        let epoch = agent.map_or(0, Agent::highest_epoch);
        let none = BTreeSet::new();
        let now = agent.map_or(&none, Agent::held);
        // Taken every time: what is touched now is judged by the rights of now.
        let touched = node.signs.take_touched();
        // This comes after everything that an agent does, and hardly ever is there news.
        if epoch == node.epoch && *now == node.held && touched.is_empty() {
            return;
        }
        let now = now.clone();
        let before = std::mem::replace(&mut node.held, now.clone());
        let mut events = Vec::new();
        if answer.is_some() && epoch > node.epoch {
            let field = field.clone();
            events.push(Event::HeardEpoch { field, epoch });
        }
        node.epoch = epoch;
        for device in before.difference(&now) {
            let (field, device) = (field.clone(), device.clone());
            events.push(Event::Left { field, device });
        }
        for device in now.difference(&before) {
            let mut grants = answer.into_iter().flat_map(|answer| &answer.grants);
            let of_it = |holding: &Holding| holding.device_id == device.as_str();
            let grant = grants.find(|grant| grant.holding.as_ref().is_some_and(of_it));
            let term = grant.and_then(|grant| grant.holding.as_ref()?.term);
            let term = term.unwrap_or_default();
            events.push(Event::Took {
                field: field.clone(),
                device: device.clone(),
                term: (term.epoch, term.sequence),
                slots: grant.and_then(|grant| grant.slots.clone()),
            });
        }
        let strange = touched
            .into_iter()
            .filter(|d| node.config.shared.contains(d) && !now.contains(d));
        for device in strange.collect::<Vec<_>>() {
            let field = field.clone();
            events.push(Event::Trespassed { field, device });
        }
        for event in events {
            self.record(event);
        }
    }

    /// Can these two machines talk, each being up and not frozen?
    fn linked(
        net: &Network,
        down: &BTreeSet<Endpoint>,
        paused: &BTreeMap<Endpoint, Timestamp>,
        a: &Endpoint,
        b: &Endpoint,
    ) -> bool {
        let runs = |e: &Endpoint| !down.contains(e) && !paused.contains_key(e);
        runs(a) && runs(b) && net.connected(a, b)
    }

    /// True time.
    pub(crate) fn now(&self) -> Timestamp {
        self.now
    }

    /// Whether a field processor can reach the bus server of this node.
    pub(crate) fn serves_field(&self, field: &Endpoint, server: &Endpoint) -> bool {
        Self::linked(&self.net, &self.down, &self.paused, field, server)
            && !self.busless.contains(server)
            && self.nodes.contains_key(server)
    }

    /// The etcd leader's uptime. Its clock is as good as true time.
    pub(crate) fn etcd_uptime(&self) -> Uptime {
        Uptime::default() + self.now.since(self.start)
    }

    fn tick(&mut self) {
        let up = self.etcd_uptime();
        let (net, down, paused) = (&self.net, &self.down, &self.paused);
        let linked = |a: &Endpoint, b: &Endpoint| Self::linked(net, down, paused, a, b);
        if let Some(leader) = self.etcd.on_tick(up, &mut self.rng, linked) {
            self.note(format!("etcd elected {leader}"));
        }
        self.tick_nodes();
        self.tick_sessions();
        self.tick_agents();
        self.tick_managers();
    }

    fn tick_agents(&mut self) {
        for field in self.field_names() {
            let Some(node) = self.fields.get_mut(&field) else {
                continue;
            };
            let Some(agent) = &mut node.agent else {
                continue;
            };
            let clock = node.clock.uptime(self.start, self.now);
            for what in agent.on_tick(clock) {
                self.record(Event::GaveUp {
                    field: field.clone(),
                    what,
                });
            }
            self.agent_acted(&field);
            let Some(node) = self.fields.get_mut(&field) else {
                continue;
            };
            let wall = node.clock.read(self.start, self.now);
            let report = node.agent.as_mut().and_then(|a| a.take_report(clock));
            let hold = node.agent.as_mut().and_then(|a| a.take_hold_request(clock));
            let signs = node.agent.as_mut().and_then(|a| a.take_signs(clock));
            let telemetry = node.counter.as_mut().and_then(|c| c.take(wall));
            let servers = node.sessions.iter().filter_map(|s| s.server().cloned());
            for server in servers.collect::<Vec<_>>() {
                if let Some(report) = &report {
                    self.send(&field, &server, Channel::ReportToGateway, report);
                }
                if let Some(request) = &hold {
                    self.send(&field, &server, Channel::HoldToGateway, request);
                }
                if let Some(signs) = &signs {
                    self.send(&field, &server, Channel::SignsToGateway, signs);
                }
                if let Some(telemetry) = &telemetry {
                    self.send(&field, &server, Channel::TelemetryToGateway, telemetry);
                }
            }
        }
    }

    fn tick_nodes(&mut self) {
        for (name, site) in NODES {
            let name = Endpoint::new(name);
            self.take_road(&name, site);
            if let Some(node) = self.nodes.get_mut(&name) {
                let now = node.clock.uptime(self.start, self.now);
                node.gateway.on_tick(now);
            }
            let request = self.ask(&name, SiteCore::on_tick).flatten();
            let decided = self.nodes.get_mut(&name);
            let decided = decided.map(|node| node.core.take_dispatches());
            self.dispatch(&name, decided.unwrap_or_default());
            self.look_at_entities(&name);
            if let Some(request) = request
                && let Some(node) = self.nodes.get(&name)
                && let Some(member) = node.endpoints.get(request.endpoint).cloned()
            {
                let request = Payload::StoreRequest(request);
                self.transmit(&name, &member, Duration::ZERO, &request);
            }
        }
        if self.now.as_millis().is_multiple_of(1_000) {
            self.look_for_lost_signs();
        }
    }

    fn tick_sessions(&mut self) {
        let mut changes = Vec::new();
        for (field, node) in &mut self.fields {
            if node.agent.is_none() {
                continue;
            }
            for session in &mut node.sessions {
                let boot_of = |server: &Endpoint| {
                    let up = Self::linked(&self.net, &self.down, &self.paused, field, server)
                        && !self.busless.contains(server);
                    if up {
                        self.boots.get(server).copied()
                    } else {
                        None
                    }
                };
                let change = session.on_tick(self.now, &mut self.rng, boot_of);
                changes.extend(change.map(|change| (field.clone(), change)));
            }
        }
        for (field, change) in changes {
            self.session_changed(&field, change);
        }
    }

    fn close_sessions(&mut self, field: &Endpoint) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        let changes: Vec<_> = node
            .sessions
            .iter_mut()
            .filter_map(|s| s.close(self.now))
            .collect();
        for change in changes {
            self.session_changed(field, change);
        }
    }

    fn session_changed(&mut self, field: &Endpoint, change: SessionChange) {
        let id = FieldProcessorId::new(field.as_str());
        let (server, up) = match &change {
            SessionChange::Up(server, _) => (server, true),
            SessionChange::Down(server, _) => (server, false),
        };
        let site = NODES.iter().find(|(node, _)| *node == server.as_str());
        let site = SiteId::new(site.map_or("", |(_, site)| *site));
        // The release before knew neither blank nor what ends it.
        let old = |machine| self.release_of(machine) == Release::Previous;
        let settles_unknown = !old(server) && !old(field);
        self.record(Event::Session {
            field: field.clone(),
            site: site.clone(),
            up,
            settles_unknown,
        });
        if let Some(node) = self.fields.get_mut(field)
            && let Some(agent) = &mut node.agent
        {
            let clock = node.clock.uptime(self.start, self.now);
            if up {
                agent.on_connect(clock, site, settles_unknown);
            } else {
                agent.on_disconnect(clock, &site);
            }
        }
        match change {
            SessionChange::Up(server, session) => {
                if let Some(node) = self.nodes.get_mut(&server) {
                    node.gateway.on_connect(id, SessionId(session));
                }
                self.note(format!("{field} connected to {server}"));
            }
            SessionChange::Down(server, session) => {
                self.note(format!("{field} disconnected from {server}"));
                // The server is told nothing. It finds out by itself, maybe after the
                // field processor has come back.
                let wait = Duration::from_millis(self.rng.between(0, 2_000));
                self.after(wait, move |world| {
                    if let Some(node) = world.nodes.get_mut(&server) {
                        node.gateway.on_disconnect(&id, SessionId(session));
                    }
                });
            }
        }
    }

    fn store_request(&mut self, member: &Endpoint, node: &Endpoint, request: &StoreRequest) {
        let (net, down, paused) = (&self.net, &self.down, &self.paused);
        let linked = |a: &Endpoint, b: &Endpoint| Self::linked(net, down, paused, a, b);
        let up = Uptime::default() + self.now.since(self.start);
        let Some(reply) = self.etcd.answer(up, member, request, linked) else {
            return;
        };
        if let StoreOutcome::Granted { epoch, .. } = reply.outcome {
            let granted = Event::Granted {
                node: node.clone(),
                epoch,
            };
            // A repeated acquire is granted again under the same epoch.
            if self.last_grant.as_ref() != Some(&granted) {
                self.last_grant = Some(granted.clone());
                self.record(granted);
            }
        }
        self.transmit(member, node, COMMIT, &Payload::StoreReply(reply));
    }

    fn store_reply(&mut self, name: &Endpoint, reply: &StoreReply) {
        let Some(node) = self.nodes.get_mut(name) else {
            return;
        };
        let clock = node.clock.uptime(self.start, self.now);
        node.core.on_store_reply(clock, reply);
        let commander = node.core.commander();
        let authority = commander.authority(clock);
        let authority = authority.zip(commander.lease().fence_at());
        let until = authority.map(|(epoch, fence)| (epoch, node.clock.truth(self.start, fence)));
        self.node_acted(name);
        if let Some((epoch, until)) = until {
            self.record(Event::Authority {
                node: name.clone(),
                epoch,
                until,
            });
        }
    }

    fn gateway_command(&mut self, gateway: &Endpoint, core: &Endpoint, command: &Command) {
        let Some(node) = self.nodes.get(gateway) else {
            return;
        };
        match node.gateway.on_command(command) {
            Delivery::Forward(field) => {
                let field = Endpoint::new(field.as_str());
                self.send(gateway, &field, Channel::GatewayToField, command);
            }
            Delivery::NoSession => {}
            Delivery::Refuse(ack) => self.send(gateway, core, Channel::GatewayToCore, &ack),
        }
    }

    fn gateway_ack(&mut self, gateway: &Endpoint, field: &Endpoint, ack: &CommandAck) {
        let field = FieldProcessorId::new(field.as_str());
        let Some(node) = self.nodes.get(gateway) else {
            return;
        };
        if node.gateway.authorises(&field, &ack.device_id) {
            let site = NODES.iter().find(|(node, _)| *node == gateway.as_str());
            let ack = &CommandAck {
                via_site: site.map_or("", |(_, site)| site).to_owned(),
                ..ack.clone()
            };
            for (core, _) in NODES {
                self.send(gateway, &core.into(), Channel::GatewayToCore, ack);
            }
        }
    }

    /// A gateway passes reports to the nodes of its own site only. The field processor
    /// reports to the other site itself.
    fn gateway_report(&mut self, gateway: &Endpoint, field: &Endpoint, report: StateReport) {
        let Some(node) = self.nodes.get(gateway) else {
            return;
        };
        let field = FieldProcessorId::new(field.as_str());
        let report = node.gateway.relay_report(&field, report);
        for core in peers_of(gateway) {
            self.send(gateway, &core, Channel::ReportToCore, &report);
        }
    }

    /// The same for measurements.
    fn gateway_telemetry(&mut self, gateway: &Endpoint, field: &Endpoint, telemetry: Telemetry) {
        let Some(node) = self.nodes.get(gateway) else {
            return;
        };
        let field = FieldProcessorId::new(field.as_str());
        let telemetry = node.gateway.relay_telemetry(&field, telemetry);
        for core in peers_of(gateway) {
            self.send(gateway, &core, Channel::TelemetryToCore, &telemetry);
        }
    }

    fn field_command(&mut self, field: &Endpoint, gateway: &Endpoint, command: &Command) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        if !node.sessions.iter().any(|s| s.server() == Some(gateway)) {
            return;
        }
        let Some(agent) = &mut node.agent else { return };
        agent.check_rights(node.clock.uptime(self.start, self.now));
        let clock = node.clock.read(self.start, self.now);
        let ack = agent.on_command(clock, command);
        let in_doubt = agent.in_doubt(command);
        self.record(Event::Decided {
            field: field.clone(),
            clock,
            command: command.clone(),
            result: ack.result(),
            in_doubt,
        });
        if self.agent_acted(field) {
            self.send(field, gateway, Channel::FieldToGateway, &ack);
        }
    }

    /// Records what followed from a call to an agent. Returns false if the agent crashed.
    fn agent_acted(&mut self, field: &Endpoint) -> bool {
        self.record_holdings(field, None);
        self.record_displays(field);
        let Some(node) = self.fields.get_mut(field) else {
            return false;
        };
        let crashed = node.signs.take_crash();
        let unsaved = node.agent.as_ref().is_some_and(Agent::unsaved);
        if unsaved != node.unsaved {
            node.unsaved = unsaved;
            self.record(Event::Unsaved {
                field: field.clone(),
                unsaved,
            });
        }
        if crashed {
            self.crash_field(field);
        }
        !crashed
    }

    fn crash_field(&mut self, field: &Endpoint) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        node.agent = None;
        let (downtime, name) = (node.crash_downtime, field.clone());
        self.record_holdings(field, None);
        self.record(Event::Stopped {
            field: field.clone(),
            crashed: true,
        });
        self.close_sessions(field);
        self.after(downtime, move |world| {
            world.set_disk_full(&name, false);
            world.start_field(&name);
        });
    }

    fn start_agent(&mut self, field: &Endpoint) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        let clock = node.clock.now(self.start, self.now);
        let boot = self.now.as_millis();
        let (config, signs, disk) = (node.config.clone(), node.signs.clone(), node.disk.clone());
        match Agent::start(config, signs, disk, boot, clock) {
            Ok(agent) => {
                // Has it be recorded either way: starting may settle a command in doubt.
                node.unsaved = !agent.unsaved();
                node.agent = Some(agent);
                let field = node.config.id.clone();
                let stations = node.stations.clone();
                node.counter = Some(Stations::new(field, stations, node.detectors.clone()));
            }
            Err(error) => self.record(Event::StartFailed {
                field: field.clone(),
                reason: error.to_string(),
            }),
        }
        self.agent_acted(field);
    }

    fn record_displays(&mut self, field: &Endpoint) {
        let changes = self.fields.get(field).map(|f| f.signs.take_changes());
        for change in changes.into_iter().flatten() {
            self.record(match change {
                SignChange::Showed(device, value) => Event::Showed {
                    field: field.clone(),
                    device,
                    value,
                },
                SignChange::Refused(device, value) => Event::Refused { device, value },
            });
        }
    }

    fn settle(&mut self, desk: &CommandDesk) {
        for (id, status) in desk.sent().clone() {
            self.record(Event::Settled { id, status });
        }
    }
}

fn owned(names: BTreeSet<&str>) -> BTreeSet<String> {
    names.into_iter().map(str::to_owned).collect()
}

/// The nodes at the site of this one, itself included.
pub(crate) fn peers_of(node: &Endpoint) -> Vec<Endpoint> {
    let site = NODES.iter().find(|(name, _)| *name == node.as_str());
    site.map(|(_, site)| nodes_at(site)).unwrap_or_default()
}

fn nodes_at(site: &str) -> Vec<Endpoint> {
    NODES
        .iter()
        .filter(|(_, s)| *s == site)
        .map(|(name, _)| (*name).into())
        .collect()
}
