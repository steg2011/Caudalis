use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_core::{CommandDesk, CommandId, DEFAULT_VALIDITY};
use caudalis_fp_agent::{Agent, AgentConfig, DeviceKind};
use caudalis_gateway::{Gateway, Routes};
use caudalis_proto::field::{Command, CommandAck, OutputValue, SourceClass};
use caudalis_proto::{Bytes, DeviceId, FieldProcessorId, Message, Timestamp};

use crate::{Endpoint, Event, History, LinkProfile, Network, NodeClock, Rng, SimDisk, SimSigns};

/// How to set up a world.
#[derive(Clone, Debug)]
pub struct WorldConfig {
    /// Every link starts with this profile.
    pub links: LinkProfile,
    /// The field processors and the devices on each.
    pub fields: BTreeMap<FieldProcessorId, BTreeMap<DeviceId, DeviceKind>>,
}

impl WorldConfig {
    /// Two field processors, which between them have two of each kind of sign.
    pub fn small(links: LinkProfile) -> Self {
        use DeviceKind::{Lane, Message, Speed};
        let field = |names: [(&str, DeviceKind); 3]| {
            names
                .into_iter()
                .map(|(id, kind)| (DeviceId::from(id), kind))
                .collect()
        };
        Self {
            links,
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

struct Packet {
    from: Endpoint,
    to: Endpoint,
    channel: Channel,
    payload: Bytes,
}

type Script = Box<dyn FnOnce(&mut World)>;

enum Task {
    Deliver(Packet),
    Script(Script),
}

struct SiteNode {
    clock: NodeClock,
    desk: CommandDesk,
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
    site: SiteNode,
    fields: BTreeMap<Endpoint, FieldNode>,
}

/// The one site node there is until the second site arrives.
const NODE: &str = "a1";

impl World {
    /// Builds the world and starts every service.
    pub fn new(config: WorldConfig, seed: u64) -> Self {
        // 24 December 2026, so that a wrong unit or a zero time stands out in a trace.
        let start = Timestamp::from_millis(1_798_070_400_000);
        let mut routes = Routes::new();
        let mut fields = BTreeMap::new();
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
            };
            fields.insert(Endpoint::new(field.as_str()), node);
        }
        let mut world = Self {
            start,
            now: start,
            next_task: 0,
            tasks: BTreeMap::new(),
            rng: Rng::new(seed),
            net: Network::new(config.links),
            history: History {
                start,
                entries: Vec::new(),
            },
            site: SiteNode {
                clock: NodeClock::default(),
                desk: CommandDesk::new(1, DEFAULT_VALIDITY),
                gateway: Gateway::new(routes),
            },
            fields,
        };
        for field in world.field_names() {
            world.start_agent(&field);
        }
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
            }
        }
        self.now = end;
    }

    /// Ends the run and returns its history, closing with what the core believes.
    pub fn finish(mut self) -> History {
        self.settle();
        self.history
    }

    /// An operator commands one device.
    pub fn operator_command(&mut self, device: &DeviceId, value: OutputValue) {
        let now = self.site.clock.read(self.start, self.now);
        let command = self
            .site
            .desk
            .issue(now, device, SourceClass::Operator, value.clone());
        self.record(Event::Issued {
            node: NODE.into(),
            id: command_id(&command),
            value,
        });
        self.send_from_core(&command);
    }

    /// Sends a command exactly as given, as a faulty core might.
    pub fn send_from_core(&mut self, command: &Command) {
        self.send(&NODE.into(), &NODE.into(), Channel::CoreToGateway, command);
    }

    /// Replaces the core's lease epoch, as a takeover would.
    pub fn new_epoch(&mut self) {
        self.settle();
        let epoch = self.site.desk.epoch() + 1;
        self.site.desk = CommandDesk::new(epoch, DEFAULT_VALIDITY);
        self.note(format!("epoch is now {epoch}"));
    }

    /// Sets how wrong a field processor's clock is.
    pub fn set_field_clock(&mut self, field: &Endpoint, clock: NodeClock) {
        if let Some(node) = self.fields.get_mut(field) {
            node.clock = clock;
        }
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
        self.send(field, &NODE.into(), Channel::FieldToGateway, ack);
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
        let payload = Bytes::from(message.encode_to_vec());
        for delay in self.net.deliveries(&mut self.rng, from, to) {
            let packet = Packet {
                from: from.clone(),
                to: to.clone(),
                channel,
                payload: payload.clone(),
            };
            self.schedule(delay, Task::Deliver(packet));
        }
    }

    fn deliver(&mut self, packet: Packet) {
        if !self.net.connected(&packet.from, &packet.to) {
            return;
        }
        match packet.channel {
            Channel::CoreToGateway | Channel::GatewayToField => {
                match Command::decode(packet.payload) {
                    Ok(command) if matches!(packet.channel, Channel::CoreToGateway) => {
                        self.gateway_command(&packet.to, &packet.from, &command);
                    }
                    Ok(command) => self.field_command(&packet.to, &packet.from, &command),
                    Err(error) => self.note(format!("undecodable command: {error}")),
                }
            }
            Channel::FieldToGateway | Channel::GatewayToCore => {
                match CommandAck::decode(packet.payload) {
                    Ok(ack) if matches!(packet.channel, Channel::FieldToGateway) => {
                        self.gateway_ack(&packet.to, &packet.from, &ack);
                    }
                    Ok(ack) => self.site.desk.on_ack(&ack),
                    Err(error) => self.note(format!("undecodable reply: {error}")),
                }
            }
        }
    }

    fn gateway_command(&mut self, gateway: &Endpoint, core: &Endpoint, command: &Command) {
        match self.site.gateway.on_command(command) {
            Ok(field) => {
                let field = Endpoint::new(field.as_str());
                self.send(gateway, &field, Channel::GatewayToField, command);
            }
            Err(refusal) => self.send(gateway, core, Channel::GatewayToCore, &refusal),
        }
    }

    fn gateway_ack(&mut self, gateway: &Endpoint, field: &Endpoint, ack: &CommandAck) {
        let field = FieldProcessorId::new(field.as_str());
        if self.site.gateway.authorises(&field, &ack.device_id) {
            self.send(gateway, &NODE.into(), Channel::GatewayToCore, ack);
        }
    }

    fn field_command(&mut self, field: &Endpoint, gateway: &Endpoint, command: &Command) {
        let Some(node) = self.fields.get_mut(field) else {
            return;
        };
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

    fn settle(&mut self) {
        let now = self.site.clock.read(self.start, self.now);
        self.site.desk.on_tick(now);
        for (id, status) in self.site.desk.sent().clone() {
            self.record(Event::Settled { id, status });
        }
    }
}

fn command_id(command: &Command) -> CommandId {
    CommandId {
        device: DeviceId::new(&command.device_id),
        epoch: command.epoch(),
        sequence: command.sequence(),
    }
}
