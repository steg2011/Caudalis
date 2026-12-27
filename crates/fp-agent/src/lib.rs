//! Field processor agent, which runs in the roadside cabinet (ADR 0005, ADR 0006).
//!
//! What belongs here: the command acceptance rules (epoch, sequence, expiry), the output
//! slots and claims, the persisted device state, the measurements of detector stations, the
//! sessions to both sites, and the link to the driver processes.
//!
//! What does not: anything that needs the whole road model. An agent knows only its own
//! devices. The first target is `aarch64-unknown-linux-musl`.

mod acceptance;
mod agent;
pub mod cabinet;
mod config;
mod displays;
mod driver_link;
mod holding;
pub mod host;
mod loops;
mod outbox;
mod ports;
mod remote_signs;
mod session;
mod slots;
mod state_file;
mod telemetry;

pub use acceptance::{Applied, Refusal, accept};
pub use agent::{
    ALGORITHM_HOLD, Agent, AgentConfig, AgentEvent, CLAIM_HOLD, DeviceConfig, DeviceKind,
    MOST_DEVICES, MaintenanceError, StartError,
};
pub use config::{Program, read_config};
pub use displays::Displays;
pub use driver_link::{Answered, DriverLink, DriverStep};
pub use loops::{Loops, StationConfig};
pub use outbox::{Outbox, Reader};
pub use ports::{ControllerRejection, Detectors, Reading, SignDriver, StateStore, StoreError};
pub use remote_signs::{Drivers, DriversConfig, DriversError, RemoteSigns, cabinet_users};
pub use session::{MAX_PATIENCE, SessionStep, SiteSession};
pub use slots::{Claim, Slots};
pub use state_file::StateFile;
pub use telemetry::Stations;
