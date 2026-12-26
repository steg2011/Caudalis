//! For writing plugins, which are processes of their own (ADR 0010, spec 007).
//!
//! What belongs here: the plugin's side of the contract in `caudalis/plugin/v1`. A
//! [`Driver`] drives signs from the cabinet. A [`SingleActive`] integration runs at every
//! node, and one of them is active. [`check_driver`] tells whether a driver in any language
//! keeps to the contract.
//!
//! For a driver whose signs sit behind controllers, [`Controllers`] has a thread for each, and [`faces`] has what a sign
//! shows, pixel by pixel.
//!
//! What does not: anything about a particular device or system. That is the plugin.

mod conformance;
mod controllers;
mod driver;
pub mod faces;
mod single;

pub use conformance::{TestSign, check_driver, check_driver_at};
pub use controllers::{Controller, Controllers};
pub use driver::{Driver, DriverConfig, Refused, Sign, run_driver, serve_driver};
pub use single::{Guard, Integration, IntegrationConfig, SingleActive, run_integration};

use caudalis_host::Incoming;
use caudalis_proto::Message;
use tokio::sync::mpsc;

/// The way to the bus and back. A test puts something else in its place.
pub struct Wire {
    send: Box<dyn Fn(String, Vec<u8>) + Send>,
    inbox: mpsc::Receiver<Incoming>,
}

impl Wire {
    /// Messages leave through `send` and arrive in `inbox`.
    pub fn new(
        send: impl Fn(String, Vec<u8>) + Send + 'static,
        inbox: mpsc::Receiver<Incoming>,
    ) -> Self {
        Self {
            send: Box::new(send),
            inbox,
        }
    }

    fn send(&self, subject: String, message: &impl Message) {
        (self.send)(subject, message.encode_to_vec());
    }
}
