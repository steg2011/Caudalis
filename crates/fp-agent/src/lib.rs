//! Field processor agent, which runs in the roadside cabinet (ADR 0005, ADR 0006).
//!
//! What belongs here: the command acceptance rules (epoch, sequence, expiry), the output
//! slots and claims, the persisted device state, the sessions to both sites, and the
//! interface southbound drivers implement.
//!
//! What does not: anything that needs the whole road model. An agent knows only its own
//! devices. The first target is `aarch64-unknown-linux-musl`.

mod acceptance;
mod agent;
mod ports;

pub use acceptance::{Applied, Refusal, accept};
pub use agent::{Agent, AgentConfig, DeviceKind, StartError};
pub use ports::{ControllerRejection, SignDriver, StateStore, StoreError};
