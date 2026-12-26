//! The controller as a master sees it: only bytes go in and come out. The master in these tests
//! has its own CRC and its own packets.
#![allow(clippy::unwrap_used)]

mod any_bytes;
mod commands;
mod faces;
mod link;
mod master;
mod plans;
