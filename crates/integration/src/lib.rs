//! A whole installation on one machine, for the slow test tier (spec 005).
//!
//! etcd and NATS run in Docker. The nodes and field processors run in this process, with
//! real clocks, files and connections. Every connection passes through a proxy that can cut
//! it without closing it.
//!
//! A failure to set this up is a failure of the test, so this crate panics freely.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod crowd;
mod database;
mod docker;
mod lab;
mod pki;
mod proxy;
mod record;

pub use crowd::{CROWD, Change, Crowd, field, run_crowd, sign, station};
pub use database::DatabaseServer;
pub use docker::Docker;
pub use lab::{ETCD, Lab, NATS_IMAGE, NODES, NodeProcess, PLUGIN, WITNESS, free_dir, site_of};
pub use pki::{Pki, bus_config};
pub use proxy::Links;
pub use record::{Entry, Event, Record};
