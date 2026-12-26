//! The simulated sign controllers behind the RTA driver (spec 039). The driver is the one for real signs, on a line in
//! memory.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use caudalis_fp_agent::{ControllerRejection, DeviceKind, SignDriver};
use caudalis_host::{Clock, random};
use caudalis_proto::demo::{Packet, SignFace};
use caudalis_proto::field::OutputValue;
use caudalis_proto::{DeviceId, Uptime};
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

struct Cabinet {
    controller: Controller,
    packets: VecDeque<Packet>,
}

impl Cabinet {
    fn note(&mut self, sent: bool, bytes: &[u8]) {
        // Each packet ends with ETX.
        for packet in bytes.split_inclusive(|byte| *byte == 3) {
            if self.packets.len() == PACKETS {
                self.packets.pop_front();
            }
            self.packets.push_back(Packet {
                sent,
                text: printed(packet),
            });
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

/// The line from the driver to a controller.
struct Wire {
    cabinet: Rc<RefCell<Cabinet>>,
    clock: Arc<dyn Clock>,
    inbox: Vec<u8>,
}

impl Line for Wire {
    fn send(&mut self, bytes: &[u8], _: Duration) -> io::Result<()> {
        let cabinet = &mut *self.cabinet.borrow_mut();
        let answer = cabinet.controller.receive(self.clock.now(), bytes);
        cabinet.note(true, bytes);
        cabinet.note(false, &answer);
        self.inbox.extend(answer);
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<Vec<u8>> {
        Ok(std::mem::take(&mut self.inbox))
    }

    fn reset(&mut self) {
        self.inbox.clear();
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
    clock: Arc<dyn Clock>,
}

/// The signs over the lanes at one place share a controller. Every other sign has its own.
fn controller_of(device: &DeviceId, kind: DeviceKind) -> &str {
    let name = device.as_str();
    match name.rsplit_once('-') {
        Some((place, _)) if kind == DeviceKind::Lane => place,
        _ => name,
    }
}

impl Controllers {
    /// Puts a controller with the RTA protocol behind every sign.
    pub fn connect(world: &mut World, clock: &Arc<dyn Clock>) -> Self {
        let mut places = BTreeMap::new();
        world.drive_through(|_, devices| {
            let mut groups: BTreeMap<&str, Vec<(&DeviceId, DeviceKind)>> = BTreeMap::new();
            for (device, config) in devices {
                let group = groups
                    .entry(controller_of(device, config.kind))
                    .or_default();
                group.push((device, config.kind));
            }
            let mut driver = Driver {
                stations: Vec::new(),
                signs: BTreeMap::new(),
                due: BTreeMap::new(),
                clock: clock.clone(),
            };
            for (address, (name, signs)) in (1..).zip(groups) {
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
                let cabinet = Rc::new(RefCell::new(Cabinet {
                    controller: Controller::new(controller, random()),
                    packets: VecDeque::new(),
                }));
                for (number, (device, kind)) in (1..).zip(&signs) {
                    let place = Place {
                        name: name.to_owned(),
                        cabinet: cabinet.clone(),
                        number,
                        kind: match kind {
                            DeviceKind::Speed => "VSS",
                            DeviceKind::Lane => "LUMS",
                            DeviceKind::Message => "VMS",
                        },
                    };
                    places.insert((*device).clone(), place);
                    driver
                        .signs
                        .insert((*device).clone(), driver.stations.len());
                }
                let config = StationConfig {
                    address,
                    seed_offset,
                    password_offset,
                    frames: 1..=60,
                    answer_within: Duration::from_millis(1),
                    signs: configs,
                };
                let line = Wire {
                    cabinet,
                    clock: clock.clone(),
                    inbox: Vec::new(),
                };
                driver.stations.push(Driven {
                    station: RefCell::new(Station::new(config, line, clock.clone())),
                    asked: Cell::new(None),
                });
            }
            Box::new(driver)
        });
        Self {
            places: Rc::new(places),
            clock: clock.clone(),
        }
    }

    /// The display of a sign fails, or is repaired. Its controller notices.
    pub fn set_dark(&self, sign: &DeviceId, dark: bool) {
        if let Some(place) = self.places.get(sign) {
            let code = if dark { DARK } else { 0 };
            let controller = &mut place.cabinet.borrow_mut().controller;
            controller.set_fault(place.number, code, self.clock.now());
        }
    }

    pub fn face(&self, sign: &DeviceId) -> Option<SignFace> {
        let place = self.places.get(sign)?;
        let cabinet = place.cabinet.borrow();
        let now = self.clock.now();
        let face = cabinet.controller.face(place.number, now)?;
        Some(SignFace {
            controller: place.name.clone(),
            address: cabinet.controller.config().address.into(),
            number: place.number.into(),
            kind: place.kind.to_owned(),
            online: cabinet.controller.online(now),
            rows: face.rows.into(),
            columns: face.columns.into(),
            pixels: face.pixels.into(),
            lines: face.lines,
            ring: face.annulus != Annulus::Off,
            packets: cabinet.packets.iter().cloned().collect(),
        })
    }
}

struct Driven {
    station: RefCell<Station<Wire>>,
    /// When its controller was last asked how it is.
    asked: Cell<Option<Uptime>>,
}

/// The driver of one field processor, in the same thread as the simulation.
struct Driver {
    stations: Vec<Driven>,
    signs: BTreeMap<DeviceId, usize>,
    /// What each sign should show, whatever became of it when it was asked.
    due: BTreeMap<DeviceId, OutputValue>,
    clock: Arc<dyn Clock>,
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
