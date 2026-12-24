//! Control algorithms, as pure functions of an ordered event sequence (ADR 0012, INV-30).
//!
//! What belongs here: functions that take a state and an event and return the new state and
//! its outputs, and the plain data types they work on, such as the road model.
//!
//! What does not: clocks, I/O, threads, randomness and unordered collections. Time arrives
//! as a field on the input event. `clippy.toml` in this crate enforces the common cases.
