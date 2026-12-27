use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

use caudalis_fp_agent::{
    ControllerRejection, Detectors, Reading, SignDriver, StateStore, StoreError,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AgentState, DeviceState, OutputValue, Slots};
use caudalis_proto::sign::SignLink;
use caudalis_proto::{Bytes, DeviceId, Message};

/// Simulated sign controllers. They keep their frame when the agent stops, as real ones do.
///
/// Clones share the same signs, so the agent can drive them while the world watches. This is the way of
/// one field processor to them. Others may have ways to the same signs (ADR 0022).
#[derive(Clone, Debug, Default)]
pub struct SimSigns(Rc<RefCell<SignState>>, Road);

/// The signs themselves, whoever drives them.
pub(crate) type Road = Rc<RefCell<Hardware>>;

#[derive(Debug, Default)]
pub(crate) struct Hardware {
    showing: BTreeMap<DeviceId, OutputValue>,
    /// Signs whose controller refuses every new frame.
    blocked: BTreeSet<DeviceId>,
    /// Signs that have failed.
    dark: BTreeSet<DeviceId>,
}

#[derive(Debug, Default)]
struct SignState {
    changes: Vec<SignChange>,
    /// The signs that this field processor has asked for something, whether that changed them or not.
    touched: BTreeSet<DeviceId>,
    /// The signs to which this field processor has no way.
    cut_off: BTreeSet<DeviceId>,
    crash: Crash,
    /// What else has to show it, such as a real driver with a simulated controller behind it.
    through: Through,
}

#[derive(Default)]
struct Through(Option<Box<dyn SignDriver>>);

impl fmt::Debug for Through {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "a driver"
        } else {
            "nothing"
        })
    }
}

/// Something a sign controller did.
#[derive(Clone, Debug, PartialEq)]
pub enum SignChange {
    /// It changed its display.
    Showed(DeviceId, OutputValue),
    /// It refused to show this.
    Refused(DeviceId, OutputValue),
}

#[derive(Debug, Default)]
enum Crash {
    #[default]
    None,
    /// The agent dies the next time it calls the controller. Its disk is frozen from then.
    Armed(SimDisk),
    Happened,
}

impl SimSigns {
    /// The way of a field processor to these signs.
    pub(crate) fn on(road: &Road) -> Self {
        Self(Rc::default(), road.clone())
    }

    /// Takes the signs that this field processor has asked for something since the last call.
    pub(crate) fn take_touched(&self) -> BTreeSet<DeviceId> {
        std::mem::take(&mut self.0.borrow_mut().touched)
    }

    /// What a sign shows. `None` if it has never been told to show anything.
    pub fn showing(&self, device: &str) -> Option<OutputValue> {
        self.1.borrow().showing.get(device).cloned()
    }

    /// Takes away the way of this field processor to a sign, or gives it back. Others may have one.
    pub fn cut_off(&self, device: &DeviceId, cut: bool) {
        let signs = &mut self.0.borrow_mut().cut_off;
        if cut {
            signs.insert(device.clone());
        } else {
            signs.remove(device);
        }
    }

    /// Has a driver show everything from now on, beginning with what the signs show now. What it refuses is refused.
    pub fn drive_through(&self, mut driver: Box<dyn SignDriver>) {
        let state = &mut *self.0.borrow_mut();
        for (device, value) in &self.1.borrow().showing {
            driver.expect(device, value);
        }
        state.through.0 = Some(driver);
    }

    /// Makes the agent die at its next call to a controller: after it has saved a command,
    /// before the sign changes. What it does after that call must be ignored.
    pub fn arm_crash(&self, disk: SimDisk) {
        self.0.borrow_mut().crash = Crash::Armed(disk);
    }

    /// Calls off a crash that has not happened.
    pub fn disarm_crash(&self) {
        self.0.borrow_mut().crash = Crash::None;
    }

    /// Did an armed crash happen? Asking resets it.
    pub fn take_crash(&self) -> bool {
        let crash = &mut self.0.borrow_mut().crash;
        let happened = matches!(crash, Crash::Happened);
        if happened {
            *crash = Crash::None;
        }
        happened
    }

    /// Makes a controller refuse every new frame, as when a permissive frame blocks it, or
    /// stop refusing.
    pub fn block(&self, device: &DeviceId, blocked: bool) {
        let signs = &mut self.1.borrow_mut().blocked;
        if blocked {
            signs.insert(device.clone());
        } else {
            signs.remove(device);
        }
    }

    /// Makes a sign fail, or repairs it. A failed sign still takes orders.
    pub fn set_dark(&self, device: &DeviceId, dark: bool) {
        let signs = &mut self.1.borrow_mut().dark;
        if dark {
            signs.insert(device.clone());
        } else {
            signs.remove(device);
        }
    }

    /// Takes what the controllers did since the last call.
    pub fn take_changes(&self) -> Vec<SignChange> {
        std::mem::take(&mut self.0.borrow_mut().changes)
    }
}

/// Simulated detector stations. Clones share the same traffic.
#[derive(Clone, Default)]
pub struct SimDetectors(Rc<RefCell<Measuring>>);

/// Reads detectors that somebody else simulates.
type Reader = Box<dyn Detectors>;

#[derive(Default)]
struct Measuring {
    set: BTreeMap<DeviceId, Reading>,
    through: Option<Reader>,
}

impl SimDetectors {
    /// Has all stations be read like this from now on.
    pub fn measure_through(&self, detectors: Reader) {
        self.0.borrow_mut().through = Some(detectors);
    }

    /// Sets what a station measures from now on. `None` if it has failed.
    pub fn set(&self, station: &DeviceId, reading: Option<Reading>) {
        let stations = &mut self.0.borrow_mut().set;
        match reading {
            Some(reading) => stations.insert(station.clone(), reading),
            None => stations.remove(station),
        };
    }
}

impl Detectors for SimDetectors {
    fn read(&mut self, station: &DeviceId) -> Option<Reading> {
        let mut measuring = self.0.borrow_mut();
        match &mut measuring.through {
            Some(detectors) => detectors.read(station),
            None => measuring.set.get(station).copied(),
        }
    }
}

impl SignDriver for SimSigns {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let mut signs = self.0.borrow_mut();
        let mut road = self.1.borrow_mut();
        let crashed = match &signs.crash {
            Crash::Armed(disk) => {
                disk.set_full(true);
                true
            }
            // The agent is dead. Only the simulator has yet to notice.
            Crash::Happened => true,
            Crash::None => false,
        };
        if crashed {
            signs.crash = Crash::Happened;
        }
        if crashed {
            return Err(ControllerRejection::NoAnswer(
                "the agent has crashed".into(),
            ));
        }
        if signs.cut_off.contains(device) {
            let nobody = "there is no way to the controller".to_owned();
            return Err(ControllerRejection::Unreachable(nobody));
        }
        signs.touched.insert(device.clone());
        let refusal = match &value.value {
            _ if road.showing.get(device) == Some(value) => None,
            _ if road.blocked.contains(device) => Some("blocked by a permissive frame".into()),
            // The panel has faces for multiples of ten only.
            Some(Value::SpeedKmh(kmh)) if !(10..=130).contains(kmh) || kmh % 10 != 0 => {
                Some(format!("no face for {kmh} km/h"))
            }
            Some(Value::Text(text)) if text.chars().count() > 60 => {
                Some("text does not fit".into())
            }
            _ => None,
        };
        if let Some(reason) = refusal {
            let refused = SignChange::Refused(device.clone(), value.clone());
            signs.changes.push(refused);
            return Err(ControllerRejection::Refused(reason));
        }
        if let Some(driver) = &mut signs.through.0
            && let Err(rejection) = driver.show(device, value)
        {
            let refused = SignChange::Refused(device.clone(), value.clone());
            signs.changes.push(refused);
            return Err(rejection);
        }
        if road.showing.get(device) != Some(value) {
            road.showing.insert(device.clone(), value.clone());
            let showed = SignChange::Showed(device.clone(), value.clone());
            signs.changes.push(showed);
        }
        Ok(())
    }

    fn expect(&mut self, device: &DeviceId, value: &OutputValue) {
        if let Some(driver) = &mut self.0.borrow_mut().through.0 {
            driver.expect(device, value);
        }
    }

    fn attend(&mut self, device: &DeviceId, held: bool) {
        if let Some(driver) = &mut self.0.borrow_mut().through.0 {
            driver.attend(device, held);
        }
    }

    fn link(&self, device: &DeviceId) -> Option<SignLink> {
        let signs = self.0.borrow();
        let driver = signs.through.0.as_ref();
        let mut link = match driver {
            Some(driver) => driver.link(device)?,
            None => SignLink {
                device_id: device.as_str().to_owned(),
                protocol: "simulated".to_owned(),
                answers: true,
                ..SignLink::default()
            },
        };
        link.answers &= !signs.cut_off.contains(device);
        Some(link)
    }

    fn healthy(&self, device: &DeviceId) -> bool {
        let signs = self.0.borrow();
        let driver = signs.through.0.as_ref();
        let there = !signs.cut_off.contains(device) && !self.1.borrow().dark.contains(device);
        there && driver.is_none_or(|driver| driver.healthy(device))
    }
}

/// A simulated disk. Clones share the same contents, so it outlives the agent.
#[derive(Clone, Debug, Default)]
pub struct SimDisk(Rc<RefCell<Disk>>);

#[derive(Debug, Default)]
struct Disk {
    contents: Option<Bytes>,
    full: bool,
}

impl SimDisk {
    /// The disk of a field processor that has run before. Nobody wants anything of its devices,
    /// and a site has said that nothing is missing.
    pub fn settled<'a>(devices: impl IntoIterator<Item = &'a DeviceId>) -> Self {
        let device = |id: &DeviceId| DeviceState {
            device_id: id.as_str().to_owned(),
            slots: Some(Slots::default()),
            ..DeviceState::default()
        };
        let state = AgentState {
            devices: devices.into_iter().map(device).collect(),
            ..AgentState::default()
        };
        let disk = Self::default();
        disk.0.borrow_mut().contents = Some(state.encode_to_vec().into());
        disk
    }

    /// Makes every save fail, or work again.
    pub fn set_full(&self, full: bool) {
        self.0.borrow_mut().full = full;
    }
}

impl StateStore for SimDisk {
    fn load(&self) -> Result<Option<Bytes>, StoreError> {
        Ok(self.0.borrow().contents.clone())
    }

    fn save(&mut self, state: Bytes) -> Result<(), StoreError> {
        let mut disk = self.0.borrow_mut();
        if disk.full {
            return Err(StoreError("disk full".into()));
        }
        disk.contents = Some(state);
        Ok(())
    }
}
