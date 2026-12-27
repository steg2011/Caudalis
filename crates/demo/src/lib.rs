//! The platform on a simulated road, in real time, with the operator API and its interface (spec
//! 028).
//!
//! What belongs here: running the simulator by the clock, serving files, and breaking parts of the
//! simulation on request. What does not: anything that decides what a sign shows.

mod cameras;
mod controllers;
mod faults;
mod loops;
mod pages;
mod site;

pub use controllers::Protocol;
pub use faults::NotDone;
pub use pages::pages;
pub use site::Demo;
