//! Field processor agent, which runs in the roadside cabinet (ADR 0005, ADR 0006).
//!
//! What belongs here: the command acceptance rules (epoch, sequence, expiry), the output
//! slots and claims, the persisted device state, the measurements of detector stations, the sessions to both sites, and the
//! interface southbound drivers implement.
//!
//! What does not: anything that needs the whole road model. An agent knows only its own
//! devices. The first target is `aarch64-unknown-linux-musl`.

mod acceptance;
mod agent;
pub mod host;
mod ports;
mod session;
mod slots;
mod state_file;
mod telemetry;

pub use acceptance::{Applied, Refusal, accept};
pub use agent::{
    Agent, AgentConfig, AgentEvent, DeviceConfig, DeviceKind, MaintenanceError,
    PROVISIONAL_ALGORITHM_TIMEOUT, PROVISIONAL_CLAIM_HOLD, StartError,
};
pub use ports::{ControllerRejection, Detectors, Reading, SignDriver, StateStore, StoreError};
pub use session::{SessionStep, SiteSession};
pub use slots::{Claim, Slots};
pub use state_file::StateFile;
pub use telemetry::Stations;
