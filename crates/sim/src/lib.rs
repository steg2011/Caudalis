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
mod log_disk;
mod managers;
mod net;
mod outcome;
mod replication;
mod rng;
mod scenarios;
mod sef;
mod sessions;
mod signs;
mod versions;
mod workload;
mod world;

pub use checks::{Violation, check};
pub use clock::NodeClock;
pub use history::{Entry, Event, History};
pub use log_disk::{DEADLY, SimLogDisk};
pub use managers::SimMachine;
pub use net::{Endpoint, LinkProfile, Network};
pub use rng::Rng;
pub use scenarios::{SCENARIOS, Scenario, run_scenario};
pub use sef::{ADELAIDE_ROAD, SEF_ROAD, busy_hour};
pub use signs::{SimDetectors, SimDisk, SimSigns};
pub use versions::{Mix, Release, new_fields};
pub use workload::{
    Report, deadly_event, road_version, run_seed, run_seed_with, run_sef_seed, run_sharing_seed,
};
pub use world::{WITNESS, World, WorldConfig};
