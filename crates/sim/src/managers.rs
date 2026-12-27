//! Field processors as machines (spec 041). The decisions are those of `caudalis-fp-manager`. What is
//! simulated is the machine: its figures, and how long a restart takes.

use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_fp_manager::{Facts, Listed, Machine, Manager, State};
use caudalis_proto::manage::{FieldOrder, FieldOrderAnswer, MachineReport, ServiceState};
use caudalis_proto::{Bytes, DecodeError, FieldProcessorId, Message, Now, Timestamp};

use crate::Endpoint;
use crate::world::{Channel, World, peers_of};

/// The service that drives the signs. Any other can be restarted and no sign notices.
const AGENT: &str = "agent";
/// How long a service takes to start.
const SERVICE_STARTS: Duration = Duration::from_secs(2);
/// How long the machine takes.
const MACHINE_STARTS: Duration = Duration::from_secs(30);

const MIB: u64 = 1 << 20;

/// A computer that does not exist.
#[derive(Clone, Debug)]
pub struct SimMachine {
    now: Timestamp,
    /// When it was switched on.
    on_since: Timestamp,
    /// A number of its own, for its addresses.
    number: u8,
    /// How many devices each service has.
    devices: BTreeMap<String, u32>,
    switched: BTreeMap<String, bool>,
    /// When each service was last started, and how often by somebody.
    started: BTreeMap<String, Timestamp>,
    /// The time that each has had a processor.
    busy: BTreeMap<String, Duration>,
    looked_at: Timestamp,
    /// What has been ordered and has not happened yet.
    restart_agent: bool,
    restart_all: bool,
}

impl SimMachine {
    /// Whether this service has started and nobody has switched it off.
    pub fn runs(&self, service: &str) -> bool {
        let started = self.started.get(service).copied();
        let since = self.now.since(started.unwrap_or(self.on_since));
        self.devices.contains_key(service)
            && self.switched.get(service) != Some(&false)
            && since >= SERVICE_STARTS
    }

    /// A machine that was switched on at `now`, with the devices of its services.
    pub fn new(now: Timestamp, number: u8, listed: &[Listed]) -> Self {
        let devices = listed.iter();
        let devices = devices.map(|service| (service.name.clone(), service.devices.len() as u32));
        Self {
            now,
            on_since: now,
            number,
            devices: devices.collect(),
            switched: BTreeMap::new(),
            started: BTreeMap::new(),
            busy: BTreeMap::new(),
            looked_at: now,
            restart_agent: false,
            restart_all: false,
        }
    }

    /// The same machine, switched on again.
    pub(crate) fn restarted(&self, now: Timestamp) -> Self {
        Self {
            now,
            on_since: now,
            looked_at: now,
            started: BTreeMap::new(),
            busy: BTreeMap::new(),
            restart_agent: false,
            restart_all: false,
            ..self.clone()
        }
    }

    /// Memory of a service, and its share of one processor in thousandths. Those of the agent and the drivers were
    /// measured on a PC (spec 042, A7), and the others are made up.
    fn needs(name: &str, devices: u32) -> (u64, u32) {
        match name {
            AGENT => (4 * MIB + u64::from(devices) * (MIB / 64), 6),
            "cabinet-bus" => (18 * MIB, 5),
            "manager" => (6 * MIB, 3),
            _ => (5 * MIB + u64::from(devices) * (MIB / 28), 4 + devices / 6),
        }
    }
}

impl Machine for SimMachine {
    fn look(&mut self) -> Facts {
        let passed = self.now.since(self.looked_at);
        self.looked_at = self.now;
        let mut services = BTreeMap::new();
        let mut used = 210 * MIB;
        for (name, devices) in &self.devices {
            if self.switched.get(name) == Some(&false) {
                let state = ServiceState::Stopped;
                services.insert(
                    name.clone(),
                    State {
                        state,
                        ..State::default()
                    },
                );
                continue;
            }
            let (memory, load) = Self::needs(name, *devices);
            used += memory;
            let started = self.started.get(name).copied().unwrap_or(self.on_since);
            let since = self.now.since(started);
            let busy = self.busy.entry(name.clone()).or_default();
            *busy += passed * load / 1_000;
            let state = if since < SERVICE_STARTS {
                ServiceState::Changing
            } else {
                ServiceState::Running
            };
            services.insert(
                name.clone(),
                State {
                    state,
                    since_ms: Some(since.as_millis() as u64),
                    restarts: 0,
                    memory_bytes: Some(memory),
                    busy: Some(*busy),
                },
            );
        }
        // The operating system has something to do as well.
        let up = self.now.since(self.on_since);
        let busy: Duration = self.busy.values().sum::<Duration>() + up * 12 / 1_000;
        let number = self.number;
        Facts {
            model: "Simulated ARM64 computer".to_owned(),
            system: "Simulated Linux".to_owned(),
            kernel: String::new(),
            architecture: "aarch64".to_owned(),
            processors: 4,
            busy: Some((busy, up * 4)),
            memory: Some((2_048 * MIB, 2_048 * MIB - used)),
            storage: Some((16_384 * MIB, 11_800 * MIB)),
            temperature_c: Some(41),
            up_ms: Some(up.as_millis() as u64),
            // From the range for documentation (RFC 5737).
            addresses: vec![
                ("eth0".to_owned(), format!("192.0.2.{number}/24")),
                ("eth1".to_owned(), "198.51.100.1/24".to_owned()),
            ],
            services,
            simulated: true,
        }
    }

    fn restart(&mut self, service: &str) -> Result<(), String> {
        self.started.insert(service.to_owned(), self.now);
        self.busy.remove(service);
        self.restart_agent |= service == AGENT;
        Ok(())
    }

    fn switch(&mut self, feature: &str, on: bool) -> Result<(), String> {
        self.switched.insert(feature.to_owned(), on);
        self.started.insert(feature.to_owned(), self.now);
        self.busy.remove(feature);
        Ok(())
    }

    fn switched(&self, feature: &str) -> Option<bool> {
        self.switched.get(feature).copied()
    }

    fn restart_all(&mut self) -> Result<(), String> {
        self.restart_all = true;
        Ok(())
    }
}

impl World {
    /// Has somebody look after a field processor, with these services. Without it a run is as it was
    /// before there were managers.
    pub fn install_manager(&mut self, field: &Endpoint, listed: Vec<Listed>) {
        let number = self.field_names().iter().position(|name| name == field);
        let number = number.unwrap_or_default() as u8 + 10;
        let machine = SimMachine::new(self.now(), number, &listed);
        if let Some(node) = self.fields.get_mut(field) {
            let id = FieldProcessorId::new(field.as_str());
            node.manager = Some(Manager::new(id, listed, machine));
        }
    }

    fn manager_now(&self) -> Now {
        Now {
            wall: self.now(),
            uptime: self.etcd_uptime(),
        }
    }

    pub(crate) fn tick_managers(&mut self) {
        let now = self.manager_now();
        for field in self.field_names() {
            let Some(node) = self.fields.get_mut(&field).filter(|node| node.on) else {
                continue;
            };
            let Some(manager) = &mut node.manager else {
                continue;
            };
            manager.machine_mut().now = now.wall;
            if let Some(report) = manager.on_tick(now) {
                self.send_to_sites(&field, Channel::MachineToGateway, &report);
            }
        }
    }

    /// Sends a message of a manager to one server of each site.
    fn send_to_sites(&mut self, field: &Endpoint, channel: Channel, message: &impl Message) {
        for site in [["a1", "a2"], ["b1", "b2"]] {
            let server = site.map(Endpoint::new).into_iter();
            let mut server = server.filter(|server| self.serves_field(field, server));
            if let Some(server) = server.next() {
                self.send(field, &server, channel, message);
            }
        }
    }

    pub(crate) fn deliver_managing(
        &mut self,
        channel: Channel,
        from: &Endpoint,
        to: &Endpoint,
        bytes: Bytes,
    ) -> Result<(), DecodeError> {
        match channel {
            Channel::OrderToGateway => {
                let order = FieldOrder::decode(bytes)?;
                let field = Endpoint::new(&order.field_processor_id);
                if self.fields.contains_key(&field) {
                    self.send(to, &field, Channel::OrderToManager, &order);
                }
            }
            Channel::OrderToManager => self.order_arrived(to, &FieldOrder::decode(bytes)?),
            Channel::MachineToGateway => {
                let report = MachineReport::decode(bytes)?;
                for core in peers_of(to) {
                    self.send(to, &core, Channel::MachineToCore, &report);
                }
            }
            Channel::MachineToCore => {
                let report = MachineReport::decode(bytes)?;
                self.ask(to, |core, now| core.on_machine_report(now.uptime, report));
            }
            Channel::AnswerToGateway => {
                let answer = FieldOrderAnswer::decode(bytes)?;
                for core in ["a1", "a2", "b1", "b2"] {
                    self.send(to, &core.into(), Channel::AnswerToCore, &answer);
                }
            }
            Channel::AnswerToCore => {
                let answer = FieldOrderAnswer::decode(bytes)?;
                self.ask(to, |core, _| core.on_order_answer(&answer));
            }
            _ => self.note(format!("a message from {from} came the wrong way")),
        }
        Ok(())
    }

    fn order_arrived(&mut self, field: &Endpoint, order: &FieldOrder) {
        let now = self.manager_now();
        let Some(node) = self.fields.get_mut(field).filter(|node| node.on) else {
            return;
        };
        let Some(manager) = &mut node.manager else {
            return;
        };
        manager.machine_mut().now = now.wall;
        let Some(answer) = manager.on_order(now, order) else {
            return;
        };
        let machine = manager.machine_mut();
        let agent = std::mem::take(&mut machine.restart_agent);
        let all = std::mem::take(&mut machine.restart_all);
        self.send_to_sites(field, Channel::AnswerToGateway, &answer);
        let name = field.clone();
        if all {
            self.stop_field(field);
            self.after(MACHINE_STARTS, move |world| world.start_field(&name));
        } else if agent {
            self.stop_agent(field);
            self.after(SERVICE_STARTS, move |world| {
                // Somebody may have switched the machine off meanwhile.
                if world.fields.get(&name).is_some_and(|node| node.on) {
                    world.start_field(&name);
                }
            });
        }
    }
}
