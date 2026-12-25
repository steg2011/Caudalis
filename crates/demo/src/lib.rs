//! The platform on a simulated road, in real time, with the operator API and its interface (spec
//! 028).
//!
//! What belongs here: running the simulator by the clock, serving files, and making signs fail on
//! request. What does not: anything that decides what a sign shows.

mod pages;
mod site;

pub use pages::pages;
pub use site::Demo;
