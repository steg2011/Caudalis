//! What the program of a site node reads before it starts the services.
//!
//! What belongs here: configuration files, and the program that puts the core, the gateway
//! and the operator API together. What does not: the services themselves.

mod config;
mod follow;
mod road;
mod versions;

pub use config::{Program, read_config};
pub use follow::Follower;
pub use road::{moved, read_road};
pub use versions::{Loaded, Refusal, Setting, Source, Unusable, Versions};
