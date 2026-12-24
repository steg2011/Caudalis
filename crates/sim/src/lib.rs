//! Deterministic simulator: sign controllers, field processors, network and clock.
//!
//! What belongs here: the virtual clock, the simulated network and its faults, simulated
//! sign controllers, the random command generator, the history recorder and the checkers
//! that compare a history with `docs/invariants.md`. Every run is a function of its seed.
//!
//! What does not: product behaviour. The simulator hosts the real crates and must not
//! reimplement what it is checking.
//!
//! Start with [`run_seed`] for a random run, or build a [`World`] to script one.

mod checks;
mod clock;
mod displays;
mod etcd;
mod history;
mod net;
mod outcome;
mod rng;
mod scenarios;
mod sessions;
mod signs;
mod workload;
mod world;

pub use checks::{Violation, check};
pub use clock::NodeClock;
pub use history::{Entry, Event, History};
pub use net::{Endpoint, LinkProfile, Network};
pub use rng::Rng;
pub use scenarios::{SCENARIOS, Scenario, run_scenario};
pub use signs::{SimDisk, SimSigns};
pub use workload::{Report, run_seed};
pub use world::{WITNESS, World, WorldConfig};
