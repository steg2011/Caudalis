//! Core services: operator commands, response plans and projections (ADR 0007, ADR 0008).
//!
//! What belongs here: the command sequencer, plan confirmation and dispatch, the operator
//! event log and the projections built from it, and each site's live view of its devices.
//!
//! What does not: algorithms. Working out what a plan should contain is a pure function in
//! `control`. This crate calls it, records the operator's decision and sends the result.

mod commander;
mod commands;
mod journal;
mod live;
mod log;
mod projection;
mod replica;
mod site;

pub use commander::{Commander, Dispatch, NotInControl};
pub use commands::{CommandDesk, CommandId, CommandStatus, DEFAULT_VALIDITY, Order};
pub use live::{LiveState, STALE_AFTER};
pub use log::{Extent, LogStore, LogStoreError, StoredLog};
pub use projection::{Projection, checksum};
pub use replica::{Replica, ReplicaConfig};
pub use site::{
    Alarm, ClearError, ConfirmError, HandoverError, PROVISIONAL_PLAN_TIMEOUT, PlanStatus,
    ProposalId, ProposeError, SiteConfig, SiteCore,
};
