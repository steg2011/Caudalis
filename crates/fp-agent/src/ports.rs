use caudalis_proto::field::OutputValue;
use caudalis_proto::{Bytes, DeviceId};

/// A sign controller refused to show a value.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("controller refused: {0}")]
pub struct ControllerRejection(pub String);

/// The southbound side: drives sign controllers.
pub trait SignDriver {
    /// Asks the controller to show a value. On an error the sign keeps its present frame.
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection>;

    /// Is the device lit and answering?
    fn healthy(&self, device: &DeviceId) -> bool;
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
