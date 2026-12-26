//! The driver for message signs, lane use signs and variable speed signs that speak the RTA protocol (spec 039, ADR 0020):
//! TSI-SP-003 issue 5.0, "Communications Protocol for Roadside Devices", of Transport for NSW. The clause numbers in the
//! comments are of that document. Its text is not in this repository.
//!
//! It has never driven a real controller.

mod codes;
mod config;
mod driver;
mod face;
mod line;
mod message;
mod packet;
mod station;

pub use config::read_config;
pub use driver::RtaSigns;
pub use face::Kind;
pub use line::{Line, TcpLine};
pub use station::{SignConfig, Station, StationConfig};
