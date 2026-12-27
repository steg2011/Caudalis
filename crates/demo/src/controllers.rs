//! The simulated sign controllers behind the RTA driver (spec 039) and the NTCIP driver (spec 040). The drivers are the
//! ones for real signs, on a line in memory.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use caudalis_fp_agent::{ControllerRejection, DeviceKind, SignDriver};
use caudalis_fp_manager::Listed;
use caudalis_host::{Clock, random};
use caudalis_ntcip_controller as ntcip;
use caudalis_ntcip_dms as ntcip_dms;
use caudalis_plugin_sdk as plugin_sdk;
use caudalis_proto::demo::{Packet, SignFace};
use caudalis_proto::field::OutputValue;
use caudalis_proto::sign::SignLink;
use caudalis_proto::{DeviceId, FieldProcessorId, Uptime};
use caudalis_rta_controller::{Annulus, Controller, ControllerConfig, Model};
use caudalis_rta_sign::{Kind, Line, SignConfig, Station, StationConfig};
use caudalis_sim::World;

/// What signs are made of here. Nobody has published the sizes of the real ones.
const PIXELS: u8 = 48;
const LINES: u8 = 4;
const CHARACTERS: u8 = 18;

const ASK_EVERY: Duration = Duration::from_secs(1);
const WITHIN: Duration = Duration::from_millis(200);
/// How many packets a controller remembers.
const PACKETS: usize = 8;
/// The display driver of the sign has failed (TSI-SP-003 5.0, C.2).
const DARK: u8 = 0x11;
/// The bit of a power failure (NTCIP 1203, 5.11.2.1.1).
const POWER: u8 = 2;

/// What the signs of the demonstration speak.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protocol {
    /// The RTA protocol (spec 039).
    Rta,
    /// NTCIP 1203 (spec 040).
    Ntcip,
    /// The message signs speak NTCIP, and all others the RTA protocol.
    #[default]
    Mixed,
}

impl FromStr for Protocol {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "rta" => Ok(Protocol::Rta),
            "ntcip" => Ok(Protocol::Ntcip),
            "mixed" => Ok(Protocol::Mixed),
            _ => Err(format!("{name} is not rta, ntcip or mixed")),
        }
    }
}

impl Protocol {
    fn is_ntcip(self, kind: DeviceKind) -> bool {
        self == Protocol::Ntcip || self == Protocol::Mixed && kind == DeviceKind::Message
    }
}

enum Simulated {
    Rta(Controller),
    Ntcip(ntcip::Controller),
}

struct Cabinet {
    controller: Simulated,
    packets: VecDeque<Packet>,
}

impl Cabinet {
    fn new(controller: Simulated) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            controller,
            packets: VecDeque::new(),
        }))
    }

    fn note(&mut self, sent: bool, text: String) {
        if self.packets.len() == PACKETS {
            self.packets.pop_front();
        }
        self.packets.push_back(Packet { sent, text });
    }

    fn note_rta(&mut self, sent: bool, bytes: &[u8]) {
        // Each packet ends with ETX.
        for packet in bytes.split_inclusive(|byte| *byte == 3) {
            self.note(sent, printed(packet));
        }
    }
}

fn printed(packet: &[u8]) -> String {
    let named = packet.iter().map(|byte| match byte {
        0x01 => "<SOH>".to_owned(),
        0x02 => "<STX>".to_owned(),
        0x03 => "<ETX>".to_owned(),
        0x06 => "<ACK>".to_owned(),
        0x15 => "<NAK>".to_owned(),
        byte => char::from(*byte).to_string(),
    });
    named.collect()
}

/// The line from the driver to a controller with the RTA protocol.
struct Wire {
    cabinet: Rc<RefCell<Cabinet>>,
    clock: Arc<dyn Clock>,
    inbox: Vec<u8>,
    place: String,
}

impl Line for Wire {
    fn send(&mut self, bytes: &[u8], _: Duration) -> io::Result<()> {
        let cabinet = &mut *self.cabinet.borrow_mut();
        let Simulated::Rta(controller) = &mut cabinet.controller else {
            return Err(io::ErrorKind::ConnectionRefused.into());
        };
        let answer = controller.receive(self.clock.now(), bytes);
        cabinet.note_rta(true, bytes);
        cabinet.note_rta(false, &answer);
        self.inbox.extend(answer);
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
        Ok(std::mem::take(&mut self.inbox))
    }

    fn reset(&mut self) {
        self.inbox.clear();
    }

    fn place(&self) -> String {
        self.place.clone()
    }
}

/// The line from the driver to a sign that speaks NTCIP.
struct Datagrams {
    cabinet: Rc<RefCell<Cabinet>>,
    clock: Arc<dyn Clock>,
    inbox: VecDeque<Vec<u8>>,
    place: String,
}

impl ntcip_dms::Line for Datagrams {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        let cabinet = &mut *self.cabinet.borrow_mut();
        let Simulated::Ntcip(controller) = &mut cabinet.controller else {
            return Err(io::ErrorKind::ConnectionRefused.into());
        };
        let answer = controller.receive(self.clock.now(), datagram);
        cabinet.note(true, ntcip_dms::describe(datagram).unwrap_or_default());
        if let Some(answer) = answer {
            cabinet.note(false, ntcip_dms::describe(&answer).unwrap_or_default());
            self.inbox.push_back(answer);
        }
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
        Ok(self.inbox.pop_front())
    }

    fn address(&self) -> Ipv4Addr {
        Ipv4Addr::LOCALHOST
    }

    fn place(&self) -> String {
        self.place.clone()
    }
}

/// A sign at its controller.
#[derive(Clone)]
struct Place {
    name: String,
    cabinet: Rc<RefCell<Cabinet>>,
    number: u8,
    kind: &'static str,
}

/// Every controller of the demonstration, to look at and to break. Clones share them.
#[derive(Clone)]
pub(crate) struct Controllers {
    places: Rc<BTreeMap<DeviceId, Place>>,
    /// Signs with NTCIP that are dark.
    dark: Rc<RefCell<BTreeSet<DeviceId>>>,
    clock: Arc<dyn Clock>,
}

/// A controller at the road, and how a driver talks to it.
#[derive(Clone)]
enum Rig {
    Rta(Rc<RefCell<Cabinet>>, StationConfig, Way),
    Ntcip(Rc<RefCell<Cabinet>>, ntcip_dms::SignConfig, Way),
}

/// Where a controller is connected. The addresses are made up.
#[derive(Clone)]
struct Way {
    place: String,
    /// Of the controller, among those of its field processor.
    number: u8,
    serial: bool,
}

impl Way {
    /// The way to the controller with this number, of the field processor with that one.
    fn new(field: usize, controller: u8, port: u16, serial: bool) -> Self {
        let place = if serial {
            format!("serial line {controller}")
        } else {
            format!("10.20.{field}.{}:{port}", u16::from(controller) + 10)
        };
        Self {
            place,
            number: controller,
            serial,
        }
    }
}

/// The signs over the lanes at one place share a controller. Every other sign has its own.
pub(crate) fn controller_of(device: &DeviceId, kind: DeviceKind) -> &str {
    let name = device.as_str();
    match name.rsplit_once('-') {
        Some((place, _)) if kind == DeviceKind::Lane => place,
        _ => name,
    }
}

impl Controllers {
    /// Puts a controller behind every sign.
    pub fn connect(
        world: &mut World,
        clock: &Arc<dyn Clock>,
        protocol: Protocol,
        serial: &BTreeSet<DeviceId>,
    ) -> Self {
        let homes = world.homes().clone();
        let mut numbers: BTreeMap<FieldProcessorId, u8> = BTreeMap::new();
        // The next free address of the field processor that a sign belongs to.
        let mut way = |sign: &DeviceId, port| {
            let home = homes.get(sign).cloned();
            let home = home.unwrap_or_else(|| FieldProcessorId::new("fp0"));
            let digits = home
                .as_str()
                .trim_start_matches(|c: char| !c.is_ascii_digit());
            let field = digits.parse().unwrap_or_default();
            let number = numbers.entry(home).or_default();
            *number += 1;
            Way::new(field, *number, port, serial.contains(sign))
        };
        let mut places = BTreeMap::new();
        // Several field processors may have a way to the same controller (ADR 0022).
        let mut rigs: BTreeMap<String, Rig> = BTreeMap::new();
        world.drive_through(|_, devices| {
            let mut groups: BTreeMap<&str, Vec<(&DeviceId, DeviceKind)>> = BTreeMap::new();
            let mut driver = Driver {
                stations: Vec::new(),
                signs: BTreeMap::new(),
                due: BTreeMap::new(),
                left: BTreeSet::new(),
                clock: clock.clone(),
            };
            for (device, config) in devices {
                if protocol.is_ntcip(config.kind) {
                    let rig = rigs.entry(device.to_string()).or_insert_with(|| {
                        let (place, config) = ntcip_sign(device, config.kind);
                        let cabinet = place.cabinet.clone();
                        places.insert(device.clone(), place);
                        Rig::Ntcip(cabinet, config, way(device, 161))
                    });
                    driver.connect(rig);
                    continue;
                }
                let group = groups
                    .entry(controller_of(device, config.kind))
                    .or_default();
                group.push((device, config.kind));
            }
            for (name, signs) in groups {
                if let Some(rig) = rigs.get(name) {
                    driver.connect(rig);
                    continue;
                }
                let way = way(signs[0].0, 4001);
                let address = way.number;
                let (mut models, mut configs) = (Vec::new(), BTreeMap::new());
                for (number, (device, kind)) in (1..).zip(&signs) {
                    let (rows, columns) = (PIXELS, PIXELS);
                    let (model, kind) = match kind {
                        DeviceKind::Speed => {
                            (Model::Vss { rows, columns }, Kind::Speed { rows, columns })
                        }
                        DeviceKind::Lane => {
                            (Model::Lums { rows, columns }, Kind::Lane { rows, columns })
                        }
                        DeviceKind::Message => {
                            let (lines, columns) = (LINES, CHARACTERS);
                            (
                                Model::Vms { lines, columns },
                                Kind::Message { lines, columns },
                            )
                        }
                    };
                    models.push(model);
                    configs.insert((*device).clone(), SignConfig { number, kind });
                }
                // Another secret for each, as it should be.
                let [seed_offset, high, low, ..] = random().to_be_bytes();
                let password_offset = u16::from_be_bytes([high, low]);
                let controller = ControllerConfig {
                    address,
                    broadcast: None,
                    seed_offset,
                    password_offset,
                    signs: models,
                    session_timeout: Duration::from_secs(120),
                };
                let controller = Controller::new(controller, random());
                let cabinet = Cabinet::new(Simulated::Rta(controller));
                for (number, (device, kind)) in (1..).zip(&signs) {
                    let place = Place {
                        name: name.to_owned(),
                        cabinet: cabinet.clone(),
                        number,
                        kind: name_of(*kind),
                    };
                    places.insert((*device).clone(), place);
                }
                let config = StationConfig {
                    address,
                    seed_offset,
                    password_offset,
                    frames: 1..=60,
                    answer_within: Duration::from_millis(1),
                    signs: configs,
                };
                let rig = Rig::Rta(cabinet, config, way);
                driver.connect(&rig);
                rigs.insert(name.to_owned(), rig);
            }
            Box::new(driver)
        });
        Self {
            places: Rc::new(places),
            dark: Rc::default(),
            clock: clock.clone(),
        }
    }

    /// The services of a field processor with these signs (spec 041).
    pub fn services<'a>(
        &self,
        signs: impl Iterator<Item = &'a DeviceId>,
        loops: Vec<String>,
    ) -> Vec<Listed> {
        let (mut rta, mut ntcip) = (Vec::new(), Vec::new());
        for sign in signs {
            let Some(place) = self.places.get(sign) else {
                continue;
            };
            let of = match place.cabinet.borrow().controller {
                Simulated::Rta(_) => &mut rta,
                Simulated::Ntcip(_) => &mut ntcip,
            };
            of.push(sign.to_string());
        }
        let service = |name: &str, title: &str, feature, devices| Listed {
            name: name.to_owned(),
            title: title.to_owned(),
            feature,
            devices,
        };
        vec![
            service("agent", "Drives the signs", false, Vec::new()),
            service("cabinet-bus", "Bus of the cabinet", false, Vec::new()),
            service("manager", "Reports on this machine", false, Vec::new()),
            service("rta", "Signs with the RTA protocol", true, rta),
            service("ntcip", "Signs with NTCIP 1203", true, ntcip),
            service(crate::loops::SERVICE, "Road loops", true, loops),
        ]
    }

    /// The display of a sign fails, or is repaired. Its controller notices.
    pub fn set_dark(&self, sign: &DeviceId, dark: bool) {
        if let Some(place) = self.places.get(sign) {
            match &mut place.cabinet.borrow_mut().controller {
                Simulated::Rta(controller) => {
                    let code = if dark { DARK } else { 0 };
                    controller.set_fault(place.number, code, self.clock.now());
                }
                Simulated::Ntcip(controller) => {
                    controller.set_error(POWER, dark);
                    let mut signs = self.dark.borrow_mut();
                    if dark {
                        signs.insert(sign.clone());
                    } else {
                        signs.remove(sign);
                    }
                }
            }
        }
    }

    pub fn face(&self, sign: &DeviceId) -> Option<SignFace> {
        let place = self.places.get(sign)?;
        let cabinet = place.cabinet.borrow();
        let now = self.clock.now();
        let mut shown = SignFace {
            controller: place.name.clone(),
            kind: place.kind.to_owned(),
            packets: cabinet.packets.iter().cloned().collect(),
            ..SignFace::default()
        };
        match &cabinet.controller {
            Simulated::Rta(controller) => {
                let face = controller.face(place.number, now)?;
                shown.protocol = "RTA".to_owned();
                shown.address = controller.config().address.into();
                shown.number = place.number.into();
                shown.online = controller.online(now);
                (shown.rows, shown.columns) = (face.rows.into(), face.columns.into());
                shown.pixels = face.pixels.into();
                shown.lines = face.lines;
                shown.ring = face.annulus != Annulus::Off;
            }
            Simulated::Ntcip(controller) => {
                shown.protocol = "NTCIP".to_owned();
                // It has no sessions: it is there or it is not.
                shown.online = true;
                if !self.dark.borrow().contains(sign) {
                    let face = controller.face(now);
                    (shown.rows, shown.columns) = (face.rows.into(), face.columns.into());
                    shown.pixels = face.pixels.into();
                    shown.lines = face.lines;
                }
            }
        }
        Some(shown)
    }
}

fn name_of(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Speed => "VSS",
        DeviceKind::Lane => "LUMS",
        DeviceKind::Message => "VMS",
    }
}

struct Driven {
    station: RefCell<Box<dyn plugin_sdk::Controller>>,
    /// When its controller was last asked how it is.
    asked: Cell<Option<Uptime>>,
    /// It is on a serial line.
    serial: bool,
}

/// The driver of one field processor, in the same thread as the simulation.
struct Driver {
    stations: Vec<Driven>,
    signs: BTreeMap<DeviceId, usize>,
    /// What each sign should show, whatever became of it when it was asked.
    due: BTreeMap<DeviceId, OutputValue>,
    /// Signs that another field processor may drive now.
    left: BTreeSet<DeviceId>,
    clock: Arc<dyn Clock>,
}

impl Driver {
    /// Adds a controller, with a line of its own to it.
    fn connect(&mut self, rig: &Rig) {
        let clock = self.clock.clone();
        let serial;
        let station: Box<dyn plugin_sdk::Controller> = match rig.clone() {
            Rig::Rta(cabinet, config, way) => {
                serial = way.serial;
                let inbox = Vec::new();
                let line = Wire {
                    place: way.place,
                    cabinet,
                    clock: clock.clone(),
                    inbox,
                };
                Box::new(Station::new(config, line, clock))
            }
            Rig::Ntcip(cabinet, config, way) => {
                serial = way.serial;
                let inbox = VecDeque::new();
                let line = Datagrams {
                    place: way.place,
                    cabinet,
                    clock: clock.clone(),
                    inbox,
                };
                Box::new(ntcip_dms::Station::new(config, line, clock, random()))
            }
        };
        let signs = station.signs().into_iter();
        let at = self.stations.len();
        self.signs.extend(signs.map(|sign| (sign.device, at)));
        self.stations.push(Driven {
            station: RefCell::new(station),
            asked: Cell::new(None),
            serial,
        });
    }
}

/// A sign that speaks NTCIP, with a controller of its own.
fn ntcip_sign(device: &DeviceId, kind: DeviceKind) -> (Place, ntcip_dms::SignConfig) {
    let (rows, columns) = (PIXELS.into(), PIXELS.into());
    let (model, driven) = match kind {
        DeviceKind::Speed => (
            ntcip::Model::Vss { rows, columns },
            ntcip_dms::Kind::Speed { rows, columns },
        ),
        DeviceKind::Lane => (
            ntcip::Model::Lums { rows, columns },
            ntcip_dms::Kind::Lane { rows, columns },
        ),
        DeviceKind::Message => {
            let (lines, columns) = (LINES.into(), CHARACTERS.into());
            (
                ntcip::Model::Vms { lines, columns },
                ntcip_dms::Kind::Message { lines, columns },
            )
        }
    };
    let community = format!("{:016x}", random());
    let controller = ntcip::ControllerConfig {
        model,
        community: community.clone(),
        volatile_messages: 20,
        changeable_messages: 0,
        graphics: 20,
        graphic_block: 1_000,
        busy: Duration::ZERO,
        colours: ntcip::Colours::Classic,
    };
    let controller = ntcip::Controller::new(controller, random());
    let cabinet = Cabinet::new(Simulated::Ntcip(controller));
    let config = ntcip_dms::SignConfig {
        device: device.clone(),
        kind: driven,
        community,
        memory: ntcip_dms::Memory::Volatile,
        messages: 1..=20,
        graphics: 1..=20,
        answer_within: Duration::from_millis(1),
    };
    let place = Place {
        name: device.to_string(),
        cabinet,
        number: 0,
        kind: name_of(kind),
    };
    (place, config)
}

impl SignDriver for Driver {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let driven = self.signs.get(device).and_then(|at| self.stations.get(*at));
        let driven = driven
            .ok_or_else(|| ControllerRejection::Unreachable("there is no such sign".to_owned()))?;
        let until = self.clock.now().uptime + WITHIN;
        let shown = driven.station.borrow_mut().show(device, value, until);
        shown.map_err(|refused| ControllerRejection::Refused(refused.0))?;
        self.due.insert(device.clone(), value.clone());
        Ok(())
    }

    fn expect(&mut self, device: &DeviceId, value: &OutputValue) {
        self.due.insert(device.clone(), value.clone());
    }

    fn attend(&mut self, device: &DeviceId, held: bool) {
        if held {
            self.left.remove(device);
            return;
        }
        self.left.insert(device.clone());
        self.due.remove(device);
        let Some(driven) = self.signs.get(device).and_then(|at| self.stations.get(*at)) else {
            return;
        };
        let mut station = driven.station.borrow_mut();
        if station
            .signs()
            .iter()
            .all(|sign| self.left.contains(&sign.device))
        {
            station.leave();
        }
    }

    fn link(&self, device: &DeviceId) -> Option<SignLink> {
        let driven = self
            .signs
            .get(device)
            .and_then(|at| self.stations.get(*at))?;
        let links = driven.station.borrow().links();
        let mut link = links
            .into_iter()
            .find(|link| link.device_id == device.as_str())?;
        link.serial = driven.serial;
        // The services of a field processor are called like this (spec 041).
        link.driver = if link.protocol == "RTA" {
            "rta"
        } else {
            "ntcip"
        }
        .to_owned();
        Some(link)
    }

    fn healthy(&self, device: &DeviceId) -> bool {
        let driven = self.signs.get(device).and_then(|at| self.stations.get(*at));
        let Some(driven) = driven else { return false };
        let mut station = driven.station.borrow_mut();
        let now = self.clock.now().uptime;
        if driven
            .asked
            .get()
            .is_none_or(|at| now.since(at) >= ASK_EVERY)
        {
            driven.asked.set(Some(now));
            let until = now + WITHIN;
            // What came of it is in what the station says of its signs.
            if station.poll(until).is_ok() {
                station.prepare(until);
            }
            // As the agent does with a driver of its own (spec 007, A4).
            for sign in station.signs() {
                let due = self
                    .due
                    .get(&sign.device)
                    .filter(|due| sign.shows.as_ref() != Some(due));
                if let Some(due) = due {
                    let _ = station.show(&sign.device, due, until);
                }
            }
        }
        let mut signs = station.signs().into_iter();
        signs.any(|sign| {
            sign.device == *device && sign.healthy && sign.shows.as_ref() == self.due.get(device)
        })
    }
}
