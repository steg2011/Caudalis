//! Reads incident detection cameras from their server over OPC UA (spec 045), as from FLIR Cascade. What is in the address
//! space of that server is not published, so the names of its nodes come from the configuration. It has only been tried with
//! the simulated server in `crates/camera-server`.

mod config;
mod watch;

pub use config::{CameraPlace, Config, Security, read_config};
pub use watch::Cameras;
