//! The driver for units that count vehicles over road loops (spec 045), such as the XL-1000 series of Excel Technology.
//!
//! No format of that series is published. The lines that this driver reads are a stand-in of our own, which only
//! the simulated unit in `crates/loop-controller` speaks. For a real unit, [`Reader`] has to be written anew from
//! the maker's document. The rest stays.

mod config;
mod lines;
mod unit;

pub use config::{UnitConfig, read_config};
pub use lines::Reader;
pub use unit::{DriverConfig, run};
