//! Deterministic simulator: sign controllers, field processors, network and clock.
//!
//! What belongs here: the virtual clock, the simulated network and its faults, simulated
//! sign controllers, the random command generator, the history recorder and the checkers
//! that compare a history with `docs/invariants.md`. Every run is a function of its seed.
//!
//! What does not: product behaviour. The simulator hosts the real crates and must not
//! reimplement what it is checking.
