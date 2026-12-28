//! Core services: operator commands, response plans and projections (ADR 0007, ADR 0008).
//!
//! What belongs here: the command sequencer, plan confirmation and dispatch, the operator
//! event log and the projections built from it, each site's live view of its devices, and the
//! comparison of what two nodes' algorithms work out.
//!
//! What does not: algorithms. Working out what a plan should contain is a pure function in
//! `control`. This crate calls it, records the operator's decision and sends the result.

mod alarms;
mod commander;
mod commands;
mod course;
mod detectors;
mod gate;
mod holders;
mod journal;
mod live;
mod log;
mod machines;
mod projection;
mod replica;
mod shadow;
mod site;

pub use alarms::{AlarmList, STANDING_KINDS};
pub use commander::{Commander, Dispatch, NotInControl};
pub use commands::{CommandDesk, CommandId, CommandStatus, DEFAULT_VALIDITY, Order, Probe, Tally};
pub use course::{Course, Setting, Source};
pub use detectors::{CameraSource, Detectors, StationState};
pub use gate::{
    Gate, Question, Said, Way, compare_releases, gate, mismatch, missing_road, road_name,
    road_number, silent,
};
pub use holders::{HoldTimes, Holders, Load, PlaceError};
pub use journal::incident_event;
pub use live::{Cabinet, FORGET_AFTER, LiveState, STALE_AFTER};
pub use log::{Extent, LogStore, LogStoreError, StoredLog};
pub use machines::{GivenOrder, KnownMachine, Machines, OrderError, OrderState, order_text};
pub use projection::Projection;
pub use replica::{Other, Replica, ReplicaConfig};
pub use shadow::ShadowCounts;
pub use site::{
    Alarm, ClearError, CommandError, ConfirmError, HandoverError, PLAN_TIMEOUT,
    PROVISIONAL_SHADOW_STEPS, Placed, PlanStatus, ProbeError, ProposalId, ProposeError, RoadSource,
    SiteConfig, SiteCore, Staged, Told,
};
