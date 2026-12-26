//! The driver for message signs, lane use signs and variable speed signs that speak NTCIP 1203 version v03 (spec 040, ADR 0017):
//! "Object Definitions for Dynamic Message Signs (DMS)", over SNMP version 1. The clause numbers in the comments are of
//! that document. Its text is not in this repository.
//!
//! It has never driven a real sign.

mod checksum;
mod codes;
mod config;
mod face;
mod line;
mod objects;
mod snmp;
mod station;

pub use config::read_config;
pub use face::Kind;
pub use line::{Line, UdpLine};
pub use snmp::describe;
pub use station::{Memory, SignConfig, Station};
