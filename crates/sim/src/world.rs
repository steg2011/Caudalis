use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_core::{CommandDesk, CommandId, Commander, DEFAULT_VALIDITY};
use caudalis_fp_agent::{Agent, AgentConfig, DeviceKind};
use caudalis_gateway::{Delivery, Gateway, Routes, SessionId};
use caudalis_lease::{LeaseConfig, LeaseManager, Scope, StoreOutcome, StoreReply, StoreRequest};
use caudalis_proto::field::{Command, CommandAck, OutputValue, SourceClass};
use caudalis_proto::{Bytes, DeviceId, FieldProcessorId, Message, Timestamp, Uptime};

use crate::etcd::EtcdCluster;
use crate::sessions::{Session, SessionChange};
use crate::{Endpoint, Event, History, LinkProfile, Network, NodeClock, Rng, SimDisk, SimSigns};

/// The site nodes, and the site each is at.
const NODES: [(&str, &str); 4] = [("a1", "a"), ("a2", "a"), ("b1", "b"), ("b2", "b")];

/// The witness. It runs an etcd member and nothing else.
pub const WITNESS: &str = "w";

/// How often timers are looked at.
const TICK: Duration = Duration::from_millis(20);

/// How long etcd takes to commit a write to a majority.
const COMMIT: Duration = Duration::from_millis(20);

/// How to set up a world.
#[derive(Clone, Debug)]
pub struct WorldConfig {
    /// Links between field processors and site nodes.
    pub field_links: LinkProfile,
    /// Links between the sites, and to the witness.
    pub wan: LinkProfile,
    /// Links between the two nodes of a site.
    pub lan: LinkProfile,
    /// The etcd member that leads at the start.
    pub etcd_leader: Endpoint,
    /// The field processors and the devices on each.
    pub fields: BTreeMap<FieldProcessorId, BTreeMap<DeviceId, DeviceKind>>,
}

impl WorldConfig {
    /// Two field processors, which between them have two of each kind of sign, on field
    /// links with the given profile. Other links are good.
    pub fn small(field_links: LinkProfile) -> Self {
        use DeviceKind::{Lane, Message, Speed};
        let field = |names: [(&str, DeviceKind); 3]| {
            names
                .into_iter()
                .map(|(id, kind)| (DeviceId::from(id), kind))
                .collect()
        };
        Self {
            field_links,
            wan: LinkProfile::steady(10),
            lan: LinkProfile::steady(1),
            etcd_leader: "a1".into(),
            fields: BTreeMap::from([
                (
                    "fp1".into(),
                    field([("speed1", Speed), ("lane1", Lane), ("msg1", Message)]),
                ),
                (
                    "fp2".into(),
                    field([("speed2", Speed), ("lane2", Lane), ("msg2", Message)]),
                ),
            ]),
        }
    }
}

/// What a message is, which on the real bus is given by its subject.
#[derive(Clone, Copy, Debug)]
enum Channel {
    CoreToGateway,
    GatewayToField,
    FieldToGateway,
    GatewayToCore,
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
    commander: Commander,
    gateway: Gateway,
}

struct FieldNode {
    clock: NodeClock,
    config: AgentConfig,
    signs: SimSigns,
    disk: SimDisk,
    crash_downtime: Duration,
    /// `None` while the agent is stopped.
    agent: Option<Agent<SimSigns, SimDisk>>,
    /// One per site.
    sessions: Vec<Session>,
}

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
    etcd: EtcdCluster,
    last_grant: Option<Event>,
    routes: Routes,
    /// Machines that are off.
    down: BTreeSet<Endpoint>,
    /// Machines that are frozen, and until when.
    paused: BTreeMap<Endpoint, Timestamp>,
    /// Counts starts of each machine.
    boots: BTreeMap<Endpoint, u64>,
    /// How wrong the site nodes' clocks are, also while they are off.
    clocks: BTreeMap<Endpoint, NodeClock>,
    /// Present while the machine is up.
    nodes: BTreeMap<Endpoint, SiteNode>,
    fields: BTreeMap<Endpoint, FieldNode>,
}

impl World {
    /// Builds the world and starts every service.
    pub fn new(config: WorldConfig, seed: u64) -> Self {
        // 24 December 2026, so that a wrong unit or a zero time stands out in a trace.
        let start = Timestamp::from_millis(1_798_070_400_000);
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
        for (field, devices) in config.fields {
            for device in devices.keys() {
                routes.insert(device.clone(), field.clone());
            }
            let node = FieldNode {
                clock: NodeClock::default(),
                config: AgentConfig {
                    devices,
                    expiry_tolerance: Duration::ZERO,
                },
                signs: SimSigns::default(),
                disk: SimDisk::default(),
                crash_downtime: Duration::ZERO,
                agent: None,
                sessions: ["a", "b"]
                    .map(|site| Session::new(nodes_at(site), start))
                    .into(),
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
            etcd: EtcdCluster::new(
                machines().map(|(name, _)| name.into()).collect(),
                config.etcd_leader,
            ),
            last_grant: None,
            routes,
            down: BTreeSet::new(),
            paused: BTreeMap::new(),
            boots: BTreeMap::new(),
            clocks: BTreeMap::from(NODES.map(|(node, _)| (node.into(), NodeClock::default()))),
            nodes: BTreeMap::new(),
            fields,
        };
        for (node, _) in NODES {
            world.start_node(&node.into());
        }
        for field in world.field_names() {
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
        all.map(|(id, kind)| (id.clone(), *kind)).collect()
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
            .filter_map(|n| n.commander.desk().cloned())
            .collect();
        for desk in desks {
            self.settle(&desk);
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
        let Some(site_node) = self.nodes.get_mut(node) else {
            return false;
        };
        let clock = site_node.clock.now(self.start, self.now);
        let issued = site_node
            .commander
            .issue(clock, device, SourceClass::Operator, value.clone());
        let Ok(dispatch) = issued else { return false };
        let id = command_id(&dispatch.command);
        self.record(Event::Issued {
            node: node.clone(),
            id,
            value,
        });
        for gateway in dispatch.gateways {
            let gateway = Endpoint::new(gateway.as_str());
            self.send(node, &gateway, Channel::CoreToGateway, &dispatch.command);
        }
        true
    }

    /// Sends a command to one node's gateway exactly as given, as a faulty core might.
    pub fn send_from_core(&mut self, node: &Endpoint, command: &Command) {
        self.send(node, node, Channel::CoreToGateway, command);
    }

    /// The node that has authority at this moment.
    pub fn holder(&self) -> Option<Endpoint> {
        let has_authority = |node: &SiteNode| {
            let clock = node.clock.uptime(self.start, self.now);
            node.commander.authority(clock).is_some()
        };
        self.nodes
            .iter()
            .find(|(_, n)| has_authority(n))
            .map(|(name, _)| name.clone())
    }

    /// Switches a machine off. Its etcd member goes with it.
    pub fn crash_node(&mut self, node: &Endpoint) {
        if self.down.insert(node.clone()) {
            self.nodes.remove(node);
            self.paused.remove(node);
            self.note(format!("{node} is down"));
        }
    }

    /// Switches a machine on. It remembers nothing but its etcd data.
    pub fn start_node(&mut self, node: &Endpoint) {
        self.down.remove(node);
        let boot = self.boots.entry(node.clone()).or_default();
        *boot += 1;
        self.note(format!("{node} is up"));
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
        let config = LeaseConfig::new(
            Scope("network".into()),
            node.as_str().into(),
            site.into(),
            endpoints.len(),
        );
        let lease = LeaseManager::new(config, self.rng.bits(), clock.uptime(self.start, self.now));
        let gateways = NODES.iter().map(|(name, _)| (*name).into()).collect();
        let site_node = SiteNode {
            clock,
            endpoints,
            commander: Commander::new(lease, gateways, DEFAULT_VALIDITY),
            gateway: Gateway::new(self.routes.clone()),
        };
        self.nodes.insert(node.clone(), site_node);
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
        if let Some(node) = self.fields.get_mut(field)
            && node.agent.take().is_some()
        {
            node.signs.disarm_crash();
            self.record(Event::Stopped {
                field: field.clone(),
                during: None,
            });
            self.close_sessions(field);
        }
    }

    /// Starts a stopped agent from its disk.
    pub fn start_field(&mut self, field: &Endpoint) {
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

    fn send(&mut self, from: &Endpoint, to: &Endpoint, channel: Channel, message: &impl Message) {
        let bytes = Bytes::from(message.encode_to_vec());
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
                Ok(ack) => {
                    if let Some(node) = self.nodes.get_mut(&to) {
                        node.commander.on_ack(&ack);
                    }
                }
                Err(error) => self.note(format!("undecodable reply: {error}")),
            },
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

    /// The etcd leader's uptime. Its clock is as good as true time.
    fn etcd_uptime(&self) -> Uptime {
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
    }

    fn tick_nodes(&mut self) {
        let mut requests = Vec::new();
        for (name, node) in &mut self.nodes {
            if self.paused.contains_key(name) {
                continue;
            }
            let clock = node.clock.now(self.start, self.now);
            if let Some(request) = node.commander.on_tick(clock)
                && let Some(member) = node.endpoints.get(request.endpoint)
            {
                requests.push((name.clone(), member.clone(), request));
            }
        }
        for (node, member, request) in requests {
            self.transmit(
                &node,
                &member,
                Duration::ZERO,
                &Payload::StoreRequest(request),
            );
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
                    let up = Self::linked(&self.net, &self.down, &self.paused, field, server);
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
        let ended = node.commander.on_store_reply(clock, reply);
        let authority = node
            .commander
            .authority(clock)
            .zip(node.commander.lease().fence_at());
        let until = authority.map(|(epoch, fence)| (epoch, node.clock.truth(self.start, fence)));
        if let Some(desk) = ended {
            self.note(format!("{name} lost the lease"));
            self.settle(&desk);
        }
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
            for (core, _) in NODES {
                self.send(gateway, &core.into(), Channel::GatewayToCore, ack);
            }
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
        let clock = node.clock.read(self.start, self.now);
        let ack = agent.on_command(clock, command);
        self.record(Event::Decided {
            field: field.clone(),
            clock,
            id: command_id(command),
            expires_at: Timestamp::from_millis(command.expires_at_ms()),
            value: command.value.clone().unwrap_or_default(),
            result: ack.result(),
        });
        self.record_displays(field);
        if self.fields.get(field).is_some_and(|f| f.signs.take_crash()) {
            self.crash_field(field, &command.device_id);
            return;
        }
        self.send(field, gateway, Channel::FieldToGateway, &ack);
    }

    fn crash_field(&mut self, field: &Endpoint, device: &str) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
        node.agent = None;
        let (downtime, name) = (node.crash_downtime, field.clone());
        self.record(Event::Stopped {
            field: field.clone(),
            during: Some(device.into()),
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
        match Agent::start(node.config.clone(), node.signs.clone(), node.disk.clone()) {
            Ok(agent) => node.agent = Some(agent),
            Err(error) => self.record(Event::StartFailed {
                field: field.clone(),
                reason: error.to_string(),
            }),
        }
        self.record_displays(field);
    }

    fn record_displays(&mut self, field: &Endpoint) {
        let changes = self.fields.get(field).map(|f| f.signs.take_changes());
        for (device, value) in changes.into_iter().flatten() {
            self.record(Event::Showed {
                field: field.clone(),
                device,
                value,
            });
        }
    }

    fn settle(&mut self, desk: &CommandDesk) {
        for (id, status) in desk.sent().clone() {
            self.record(Event::Settled { id, status });
        }
    }
}

fn nodes_at(site: &str) -> Vec<Endpoint> {
    NODES
        .iter()
        .filter(|(_, s)| *s == site)
        .map(|(name, _)| (*name).into())
        .collect()
}

fn command_id(command: &Command) -> CommandId {
    CommandId {
        device: DeviceId::new(&command.device_id),
        epoch: command.epoch(),
        sequence: command.sequence(),
    }
}
