//! What the program of a site node reads before it starts the services.
//!
//! What belongs here: configuration files, and the program that puts the core, the gateway
//! and the operator API together. What does not: the services themselves.

mod config;
mod road;

pub use config::{Program, read_config};
pub use road::read_road;
