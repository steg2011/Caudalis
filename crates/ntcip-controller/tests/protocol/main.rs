//! The controller as a management station sees it: only datagrams go in and come out. The
//! station in these tests has its own SNMP and its own CRC.
#![allow(clippy::unwrap_used)]

mod activation;
mod any_requests;
mod faces;
mod graphics;
mod messages;
mod snmp;
mod station;
