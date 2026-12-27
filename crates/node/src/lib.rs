//! Runs one node of a site on a real machine.
//!
//! What belongs here: the loop that gives the core and the gateway their messages, clocks,
//! disk and lease store, and passes on what they return.
//!
//! What does not: any rule about control. Those are in `core`, `gateway` and `lease`, which
//! the simulator runs without this crate.

mod host;
mod log_file;
mod members;
mod metrics;
mod plugin_lease;

pub use host::{
    Core, NodeAddress, NodeConfig, NodeEvent, NodeHandle, Runner, StartError, Stopped, bus_users,
    check, start,
};
pub use log_file::LogFile;
pub use plugin_lease::PLUGIN_SCOPE;
