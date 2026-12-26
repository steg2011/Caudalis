//! Control algorithms, as pure functions of an ordered event sequence (ADR 0012, INV-30).
//!
//! What belongs here: functions that take a state and an event and return the new state and
//! its outputs, and the plain data types they work on, such as the road model.
//!
//! What does not: clocks, I/O, threads, randomness and unordered collections. Time arrives
//! as a field on the input event. `clippy.toml` in this crate enforces the common cases.

mod adjust;
mod behaviour;
mod closure;
pub mod fixture;
mod lanes;
mod plan;
mod road;
mod speed;
mod working;

pub use adjust::Changes;
pub use behaviour::behaviour;
pub use lanes::{LaneChange, Side};
pub use plan::{
    Conflict, ConflictingSigns, Incident, IncidentKind, PlanEvent, PlanRules, PlanState,
    PlanValues, Proposal, Proposed, Response, step,
};
pub use road::{Corridor, DEFAULT_MAX_STEP_KMH, Gantry, Join, Plate, RoadModel, StaticSign};
pub use speed::{PROVISIONAL_SPEED_RULES, SpeedRules, speed_step};
pub use working::{Reason, Warning, Working};
