//! A simulated roadside sign controller for the RTA protocol: the slave of TSI-SP-003 issue 5.0.
//!
//! What belongs here: what the document asks of a controller of variable message signs, lane
//! use signs and variable speed signs, as strictly as the document allows. Whoever wants to
//! know whether a driver keeps to the protocol tries it against this. Numbers such as
//! "3.6.3.7" in the comments are clauses of the document.
//!
//! What does not: anything that a driver knows. The two are written apart from the same
//! document, so that a mistake in reading it shows up between them. This crate must never
//! share code with the driver.
//!
//! Where the document is silent or says two things, the comment at the place says which
//! reading was chosen.

mod application;
mod calendar;
mod codes;
mod commands;
mod controller;
mod crc;
mod face;
mod faults;
mod font;
mod frame;
mod link;
mod message;
mod model;
mod password;
mod plan;
mod reports;
mod store;

pub use controller::Controller;
pub use face::{Annulus, Face, Lanterns};
pub use model::{ControllerConfig, Model};
