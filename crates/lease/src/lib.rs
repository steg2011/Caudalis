//! Control lease, epoch and self-fencing logic (ADR 0002, ADR 0003).
//!
//! What belongs here: the lease store interface, the state machine that acquires, renews
//! and releases the lease, the epoch that goes with it, and the self-fence deadline after
//! which a holder must stop commanding.
//!
//! What does not: what a node does with the lease once it has it. That is `core`.

mod manager;
mod memory;
mod store;

pub use manager::{LeaseConfig, LeaseEvent, LeaseManager};
pub use memory::MemoryStore;
pub use store::{LeaseId, Scope, StoreOp, StoreOutcome, StoreReply, StoreRequest};
