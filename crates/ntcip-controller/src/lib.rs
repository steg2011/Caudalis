//! A simulated message sign controller that speaks NTCIP 1203 v03 over SNMP version 1.
//!
//! What belongs here: what the document asks of a full matrix sign, as strictly as the document
//! allows. Whoever wants to know whether a driver keeps to the standard tries it against this.
//! Numbers such as "4.3.5" in the comments are clauses of NTCIP 1203 v03.05. SNMP is RFC 1157.
//!
//! What does not: anything that a driver knows. The two are written apart from the same
//! document, so that a mistake in reading it shows up between them. This crate must never
//! share code with the driver.
//!
//! Where the document is silent or says two things, the comment at the place starts with
//! "Reading:" and says which one was chosen.

mod activation;
mod ber;
mod codes;
mod controller;
mod crc;
mod face;
mod font;
mod graphics;
mod messages;
mod mib;
mod model;
mod multi;
mod page;
mod read;
mod requests;
mod snmp;
mod write;

pub use activation::Refused;
pub use controller::Controller;
pub use face::Face;
pub use model::{Colours, ControllerConfig, Model};
