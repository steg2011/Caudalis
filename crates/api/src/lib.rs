//! The operator API: what an operator's console or script talks to (spec 008).
//!
//! What belongs here: HTTP and WebSocket, who may do what, the copy of the node's picture that
//! readers are served from, and a client.
//!
//! What does not: any decision about the road. Those are in `core`. Messages are in `proto`.

mod board;
mod client;
mod json;
mod operators;
mod routes;
mod server;
mod show;
mod visitors;

pub use board::alarm;
pub use client::{Client, ClientError, Watch};
pub use json::{BadJson, from_json, to_json};
pub use operators::{Operator, Operators, OperatorsError, Role, token_hash};
pub use routes::route_list;
pub use server::{Api, ApiConfig, GroupChange, Site};
