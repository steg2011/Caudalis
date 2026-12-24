use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use caudalis_fp_agent::{ControllerRejection, SignDriver, StateStore, StoreError};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{Bytes, DeviceId};

/// Simulated sign controllers. They keep their frame when the agent stops, as real ones do.
///
/// Clones share the same signs, so the agent can drive them while the world watches.
#[derive(Clone, Debug, Default)]
pub struct SimSigns(Rc<RefCell<SignState>>);

#[derive(Debug, Default)]
struct SignState {
    showing: BTreeMap<DeviceId, OutputValue>,
    changes: Vec<(DeviceId, OutputValue)>,
    crash: Crash,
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
    /// What a sign shows. `None` if it has never been told to show anything.
    pub fn showing(&self, device: &str) -> Option<OutputValue> {
        self.0.borrow().showing.get(device).cloned()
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

    /// Takes the display changes made since the last call.
    pub fn take_changes(&self) -> Vec<(DeviceId, OutputValue)> {
        std::mem::take(&mut self.0.borrow_mut().changes)
    }
}

impl SignDriver for SimSigns {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let mut signs = self.0.borrow_mut();
        let crashed = match &signs.crash {
            Crash::Armed(disk) => {
                disk.set_full(true);
                true
            }
            _ => false,
        };
        if crashed {
            signs.crash = Crash::Happened;
        }
        match &value.value {
            // The panel has faces for multiples of ten only.
            Some(Value::SpeedKmh(kmh)) if !(10..=130).contains(kmh) || kmh % 10 != 0 => {
                return Err(ControllerRejection(format!("no face for {kmh} km/h")));
            }
            Some(Value::Text(text)) if text.chars().count() > 60 => {
                return Err(ControllerRejection("text does not fit".into()));
            }
            _ => {}
        }
        if !crashed && signs.showing.get(device) != Some(value) {
            signs.showing.insert(device.clone(), value.clone());
            signs.changes.push((device.clone(), value.clone()));
        }
        Ok(())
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
