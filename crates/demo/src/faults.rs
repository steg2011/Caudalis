//! What can fail in the demonstration, and how to break and repair it (spec 034, A12).

use std::collections::{BTreeMap, BTreeSet};

use caudalis_fp_agent::DeviceKind;
use caudalis_proto::demo::{Fault, Part, Simulation};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{DeviceId, FieldProcessorId};
use caudalis_sim::{Endpoint, WITNESS, World, WorldConfig};

use crate::controllers::Controllers;

const SITES: [(&str, [&str; 2]); 2] = [("a", ["a1", "a2"]), ("b", ["b1", "b2"])];

/// Breaks this part of the world, or repairs it.
type Switch = Box<dyn Fn(&mut World, bool)>;

struct Thing {
    kind: &'static str,
    place: String,
    faults: Vec<(&'static str, Switch)>,
}

/// Everything that can fail, and what has.
pub(crate) struct Faults {
    things: BTreeMap<String, Thing>,
    /// In the order in which people read them.
    order: Vec<String>,
    active: BTreeSet<(String, &'static str)>,
}

/// Why nothing was broken or repaired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotDone {
    /// There is no such part, or it cannot fail like that.
    Unknown,
    /// The cabinet of the sign is off, so nobody can set anything there.
    CabinetOff,
}

impl Faults {
    pub fn new(config: &WorldConfig, world: &World, controllers: &Controllers) -> Self {
        let mut faults = Self {
            things: BTreeMap::new(),
            order: Vec::new(),
            active: BTreeSet::new(),
        };
        let node = |name: &str| Endpoint::new(name);
        let off = |machine: Endpoint| -> Switch {
            Box::new(move |world, broken| match broken {
                true => world.crash_node(&machine),
                false => world.start_node(&machine),
            })
        };
        for (site, nodes) in SITES {
            for name in nodes {
                let (bus, disk) = (node(name), node(name));
                let switches: Vec<(_, Switch)> = vec![
                    ("off", off(node(name))),
                    ("bus", Box::new(move |world, on| world.stop_bus(&bus, on))),
                    (
                        "disk",
                        Box::new(move |world, on| world.set_log_disk_full(&disk, on)),
                    ),
                ];
                let place = format!("Site {}", site.to_uppercase());
                faults.add(name, "server", place, switches);
            }
        }
        let witness = vec![("off", off(node(WITNESS)))];
        faults.add(WITNESS, "server", "Witness".to_owned(), witness);
        for field in config.fields.keys() {
            let (off, disk) = (node(field.as_str()), node(field.as_str()));
            let (way, guests) = (node(field.as_str()), config.guests.get(field));
            let own = config.fields.get(field).into_iter().flatten();
            let networked = own.map(|(sign, _)| sign).filter(|sign| {
                let mut others = config.guests.values();
                others.any(|guests| guests.contains(*sign))
            });
            let networked: Vec<_> = networked
                .chain(guests.into_iter().flatten())
                .cloned()
                .collect();
            let switches: Vec<(_, Switch)> = vec![
                (
                    "network",
                    Box::new(move |world, on| {
                        for sign in &networked {
                            world.cut_off_sign(&way, sign, on);
                        }
                    }),
                ),
                (
                    "off",
                    Box::new(move |world, broken| match broken {
                        true => world.stop_field(&off),
                        false => world.start_field(&off),
                    }),
                ),
                (
                    "disk",
                    Box::new(move |world, on| world.set_disk_full(&disk, on)),
                ),
            ];
            let signs = config.fields.get(field).map_or(0, BTreeMap::len);
            let place = format!("{signs} signs");
            faults.add(field.as_str(), "cabinet", place, switches);
        }
        let machines = |site: usize| SITES[site].1.map(Endpoint::new).to_vec();
        let mut link = |name: String, place: String, left: Vec<Endpoint>, right: Vec<Endpoint>| {
            let cut: Switch = Box::new(move |world, cut| world.set_cut(&left, &right, cut));
            faults.add(&name, "link", place, vec![("cut", cut)]);
        };
        let between = "Site A to site B".to_owned();
        link("a-b".to_owned(), between, machines(0), machines(1));
        for (at, (site, _)) in SITES.into_iter().enumerate() {
            let upper = site.to_uppercase();
            let witness = vec![node(WITNESS)];
            let place = format!("Site {upper} to the witness");
            link(format!("{site}-{WITNESS}"), place, machines(at), witness);
        }
        for field in world.field_names() {
            for (at, (site, _)) in SITES.into_iter().enumerate() {
                let place = format!("Site {} to {}", site.to_uppercase(), field.as_str());
                let name = format!("{site}-{}", field.as_str());
                link(name, place, machines(at), vec![field.clone()]);
            }
        }
        for (field, devices) in &config.fields {
            for (sign, device) in devices {
                if config.road.canary.as_ref() != Some(sign) {
                    faults.add_sign(field, sign, device.kind, controllers.clone());
                }
            }
        }
        faults
    }

    fn add_sign(
        &mut self,
        field: &FieldProcessorId,
        sign: &DeviceId,
        kind: DeviceKind,
        controllers: Controllers,
    ) {
        let (dark, refuses, local) = (sign.clone(), sign.clone(), sign.clone());
        // What somebody at the cabinet might set for a test.
        let value: OutputValue = match kind {
            DeviceKind::Speed => Value::SpeedKmh(40).into(),
            DeviceKind::Lane => Value::Lane(LaneState::Closed.into()).into(),
            _ => Value::Text("TEST".to_owned()).into(),
        };
        let switches: Vec<(_, Switch)> = vec![
            (
                "dark",
                Box::new(move |world, on| {
                    controllers.set_dark(&dark, on);
                    world.set_dark(&dark, on);
                }),
            ),
            (
                "refuses",
                Box::new(move |world, on| world.block_sign(&refuses, on)),
            ),
            (
                "local",
                Box::new(move |world, on| {
                    world.set_maintenance(&local, on.then(|| value.clone()));
                }),
            ),
        ];
        self.add(sign.as_str(), "sign", field.as_str().to_owned(), switches);
    }

    fn add(
        &mut self,
        name: &str,
        kind: &'static str,
        place: String,
        faults: Vec<(&'static str, Switch)>,
    ) {
        let thing = Thing {
            kind,
            place,
            faults,
        };
        self.order.push(name.to_owned());
        self.things.insert(name.to_owned(), thing);
    }

    /// Breaks a part or repairs it. What is so already stays so.
    pub fn set(
        &mut self,
        world: &mut World,
        part: &str,
        fault: &str,
        broken: bool,
    ) -> Result<(), NotDone> {
        let thing = self.things.get(part).ok_or(NotDone::Unknown)?;
        let mut faults = thing.faults.iter();
        let (fault, switch) = faults
            .find(|(name, _)| *name == fault)
            .ok_or(NotDone::Unknown)?;
        let key = (part.to_owned(), *fault);
        if self.active.contains(&key) == broken {
            return Ok(());
        }
        // Another field processor may drive the sign now (ADR 0022).
        let off = |cabinet: &Endpoint| self.active.contains(&(cabinet.to_string(), "off"));
        let cabinet = world.field_of(&DeviceId::new(part));
        if *fault == "local" && cabinet.is_some_and(|cabinet| off(&cabinet)) {
            return Err(NotDone::CabinetOff);
        }
        switch(world, broken);
        if broken {
            self.active.insert(key);
        } else {
            self.active.remove(&key);
        }
        Ok(())
    }

    /// Repairs everything. The machines first: a sign can only be given back by a cabinet that runs.
    pub fn repair(&mut self, world: &mut World) {
        let (off, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.active)
            .into_iter()
            .partition(|(_, fault)| *fault == "off");
        for (part, fault) in off.into_iter().chain(rest) {
            let switch = self.things.get(&part).map(|thing| thing.faults.iter());
            if let Some((_, switch)) = switch.and_then(|mut f| f.find(|(name, _)| *name == fault)) {
                switch(world, false);
            }
        }
    }

    pub fn show(&self, connected_to: &str) -> Simulation {
        let parts = self.order.iter().filter_map(|name| {
            let thing = self.things.get(name)?;
            let faults = thing.faults.iter().map(|(fault, _)| Fault {
                name: (*fault).to_owned(),
                active: self.active.contains(&(name.clone(), *fault)),
            });
            Some(Part {
                name: name.clone(),
                kind: thing.kind.to_owned(),
                place: thing.place.clone(),
                faults: faults.collect(),
            })
        });
        Simulation {
            parts: parts.collect(),
            connected_to: connected_to.to_owned(),
        }
    }
}
