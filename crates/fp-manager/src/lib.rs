//! Looks after a field processor as a machine (ADR 0021): tells the sites how it is, restarts its
//! services or all of it, and switches features on and off.
//!
//! What belongs here: which orders are carried out, reading the machine, and systemd.
//!
//! What does not: anything about what a sign shows. That is the agent's, which goes on without this.

mod config;
mod link;
mod machine;
mod manager;

pub use config::{Program, read_config};
pub use link::Sites;
pub use machine::Linux;
pub use manager::{Facts, Listed, Machine, Manager, REPORT_EVERY, State};
