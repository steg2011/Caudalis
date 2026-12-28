use caudalis_proto::field::OutputValue;
use caudalis_proto::sign::SignLink;
use caudalis_proto::{Bytes, DeviceId};

/// A sign was not brought to show a value.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ControllerRejection {
    /// Its controller says no.
    #[error("controller refused: {0}")]
    Refused(String),
    /// There is no way to its controller. Nothing was asked, and no time was lost.
    #[error("controller not reached: {0}")]
    Unreachable(String),
    /// There was no answer in time. The sign may show the value all the same.
    #[error("no answer: {0}")]
    NoAnswer(String),
}

/// The southbound side: drives sign controllers.
pub trait SignDriver {
    /// Asks the controller to show a value. On an error the sign keeps its present frame.
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection>;

    /// This is what the device should show, whatever became of it when it was asked. For a
    /// driver that may not be there, or not answer in time: it is to see to it when it can.
    fn expect(&mut self, _device: &DeviceId, _value: &OutputValue) {}

    /// Is the device lit and answering?
    fn healthy(&self, device: &DeviceId) -> bool;

    /// Whether this field processor looks after the device from now on (ADR 0022). If not, nobody may
    /// touch it before the next call says otherwise. Only called for one that others could drive too.
    fn attend(&mut self, _device: &DeviceId, _held: bool) {}

    /// How the device is connected, and whether its controller answers. `None` if that is not known (ADR 0024).
    fn link(&self, _device: &DeviceId) -> Option<SignLink> {
        None
    }

    /// Whether the device could be driven, as far as is known without asking it.
    fn ready(&self, _device: &DeviceId) -> bool {
        true
    }
}

/// What a detector station has counted since it was last read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// How many vehicles have passed.
    pub vehicles: u32,
    /// Their mean speed. Zero if none has passed.
    pub speed_kmh: u32,
    /// How much of the time a vehicle stood over the detector, in thousandths.
    pub occupancy_permille: u32,
}

/// The southbound side: reads detector stations.
pub trait Detectors {
    /// What a station has counted since the last call. `None` if it does not answer.
    fn read(&mut self, station: &DeviceId) -> Option<Reading>;
}

impl<D: Detectors + ?Sized> Detectors for Box<D> {
    fn read(&mut self, station: &DeviceId) -> Option<Reading> {
        (**self).read(station)
    }
}

/// Saved state could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("state store: {0}")]
pub struct StoreError(pub String);

/// The field processor's disk.
pub trait StateStore {
    /// The last saved state, or `None` on first boot.
    fn load(&self) -> Result<Option<Bytes>, StoreError>;

    /// Replaces the saved state. It must be all or nothing, and on disk before it returns.
    fn save(&mut self, state: Bytes) -> Result<(), StoreError>;
}
