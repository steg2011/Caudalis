//! What several tests need.

use caudalis_proto::field::{AgentState, DeviceState, Slots};
use caudalis_proto::{Bytes, Message};

/// The disk of a field processor that has run before. Nobody wants anything of its devices, and a
/// site has said that nothing is missing, so they show their defaults (ADR 0013).
pub fn settled(devices: &[&str]) -> Bytes {
    let device = |id: &&str| DeviceState {
        device_id: (*id).to_owned(),
        slots: Some(Slots::default()),
        ..DeviceState::default()
    };
    let state = AgentState {
        devices: devices.iter().map(device).collect(),
        ..AgentState::default()
    };
    state.encode_to_vec().into()
}
