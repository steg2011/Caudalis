use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, AgentState, Command, CommandAck, DeviceState, OutputValue};
use caudalis_proto::{DecodeError, DeviceId, Message, Timestamp};
use tracing::{debug, error, info, warn};

use crate::acceptance::{Applied, Refusal, accept};
use crate::ports::{SignDriver, StateStore, StoreError};

/// What a device can display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    /// Variable speed sign.
    Speed,
    /// Lane-use sign.
    Lane,
    /// Variable message sign.
    Message,
}

impl DeviceKind {
    fn suits(self, value: &OutputValue) -> bool {
        matches!(
            (self, &value.value),
            (Self::Speed, Some(Value::SpeedKmh(_)))
                | (Self::Lane, Some(Value::Lane(1..=4)))
                | (Self::Message, Some(Value::Text(_)))
        )
    }
}

/// Settings of one field processor.
#[derive(Clone, Debug)]
pub struct AgentConfig {
    /// The devices wired to it.
    pub devices: BTreeMap<DeviceId, DeviceKind>,
    /// How far past its expiry a command is still accepted, to allow for clock error.
    pub expiry_tolerance: Duration,
}

/// The agent could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The saved state could not be read.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The saved state is not valid.
    #[error("saved state is corrupt: {0}")]
    Corrupt(#[from] DecodeError),
}

#[derive(Clone, Debug, Default)]
struct Device {
    /// The last command accepted, whether or not the controller then showed it.
    applied: Option<Applied>,
    /// Why the controller refused that command, if it did.
    rejection: Option<String>,
    /// What the device is known to show.
    output: Option<OutputValue>,
    /// The value of the last command while the controller has not yet answered. It matters
    /// only on disk: it tells a restarted agent to finish the job.
    pending: Option<OutputValue>,
}

/// The field processor agent: decides which commands to apply and drives the signs.
pub struct Agent<D, S> {
    config: AgentConfig,
    driver: D,
    store: S,
    highest_epoch: u64,
    devices: BTreeMap<DeviceId, Device>,
}

impl<D: SignDriver, S: StateStore> Agent<D, S> {
    /// Starts from the saved state and shows every saved output again, so that a restart
    /// changes nothing on the road (INV-15).
    pub fn start(config: AgentConfig, driver: D, store: S) -> Result<Self, StartError> {
        let saved = match store.load()? {
            Some(bytes) => AgentState::decode(bytes)?,
            None => AgentState::default(),
        };
        let mut agent = Self {
            config,
            driver,
            store,
            highest_epoch: saved.highest_epoch,
            devices: BTreeMap::new(),
        };
        for device in saved.devices {
            let id = DeviceId::new(&device.device_id);
            let applied = match (device.applied_epoch, device.applied_sequence) {
                (Some(epoch), Some(sequence)) => Some(Applied { epoch, sequence }),
                _ => None,
            };
            let mut restored = Device {
                applied,
                rejection: device.controller_rejection,
                output: device.output,
                pending: None,
            };
            let suits = |value: &OutputValue| {
                let kind = agent.config.devices.get(&id);
                kind.is_some_and(|kind| kind.suits(value))
            };
            // Finish a command that was saved but perhaps not shown.
            if let Some(value) = device.pending_output.filter(suits) {
                match agent.driver.show(&id, &value) {
                    Ok(()) => restored.output = Some(value),
                    Err(rejection) => {
                        warn!(device = %id, %rejection, "controller refused the last command");
                        restored.rejection = Some(rejection.to_string());
                    }
                }
            }
            match &restored.output {
                Some(value) if suits(value) => {
                    if let Err(rejection) = agent.driver.show(&id, value) {
                        // Keep it. The controller showed it before and holds its own frame.
                        warn!(device = %id, %rejection, "saved output refused at start");
                    }
                }
                Some(_) => warn!(device = %id, "saved output is for a device no longer here"),
                None => {}
            }
            agent.devices.insert(id, restored);
        }
        Ok(agent)
    }

    /// Decides on a command from either site and applies it if it is current.
    pub fn on_command(&mut self, now: Timestamp, command: &Command) -> CommandAck {
        let header = match command.header() {
            Ok(header) => header,
            Err(missing) => {
                warn!(device = %command.device_id, %missing, "command refused");
                return command.ack(AckResult::Malformed, missing.to_string());
            }
        };
        let (device, epoch) = (header.device.clone(), header.epoch);

        let Some(kind) = self.config.devices.get(&device) else {
            warn!(%device, epoch, "command for a device this field processor does not have");
            return command.ack(AckResult::UnknownDevice, "");
        };
        let value = match &command.value {
            Some(value) if kind.suits(value) => value.clone(),
            _ => {
                warn!(%device, epoch, ?kind, "command value does not suit the device");
                return command.ack(AckResult::Malformed, format!("not a {kind:?} value"));
            }
        };

        // Nothing counts as seen until it is on disk, or a restart would forget the fence.
        let highest_before = self.highest_epoch;
        self.highest_epoch = highest_before.max(epoch);
        let before = self.devices.get(&device).cloned().unwrap_or_default();
        let applied = match accept(
            &header,
            self.highest_epoch,
            before.applied,
            now,
            self.config.expiry_tolerance,
        ) {
            Ok(applied) => applied,
            Err(refusal) => {
                debug!(%device, epoch, sequence = header.sequence, %refusal, "command not applied");
                if self.highest_epoch > highest_before
                    && let Err(error) = self.save()
                {
                    error!(%device, epoch, %error, "could not save the new epoch");
                    self.highest_epoch = highest_before;
                    return command.ack(AckResult::StorageFailed, error.to_string());
                }
                if let (Refusal::AlreadyApplied, Some(rejection)) = (refusal, before.rejection) {
                    return command.ack(AckResult::ControllerRejected, rejection);
                }
                return command.ack(refusal.into(), refusal.to_string());
            }
        };

        // Save first. If we stop between saving and showing, the restart shows the new
        // value; the other way round it would put the old one back.
        self.devices.insert(
            device.clone(),
            Device {
                applied: Some(applied),
                rejection: None,
                output: before.output.clone(),
                pending: Some(value.clone()),
            },
        );
        if let Err(error) = self.save() {
            error!(%device, epoch, %error, "command not applied");
            self.devices.insert(device, before);
            self.highest_epoch = highest_before;
            return command.ack(AckResult::StorageFailed, error.to_string());
        }
        let shown = self.driver.show(&device, &value);
        let mut settled = Device {
            applied: Some(applied),
            ..before
        };
        if let Err(rejection) = shown {
            warn!(%device, epoch, %rejection, "controller refused the command");
            // The sequence stays used, and the sign keeps what it was showing.
            settled.rejection = Some(rejection.to_string());
            self.devices.insert(device.clone(), settled);
            if let Err(error) = self.save() {
                // The disk still says "pending", so a restart asks the controller again.
                error!(%device, epoch, %error, "could not save the refusal");
            }
            return command.ack(AckResult::ControllerRejected, rejection.to_string());
        }
        settled.rejection = None;
        settled.output = Some(value);
        self.devices.insert(device.clone(), settled);
        info!(%device, epoch, sequence = applied.sequence, "command applied");
        command.ack(AckResult::Applied, "")
    }

    /// What a device is known to show, if anything has been commanded.
    pub fn output(&self, device: &str) -> Option<&OutputValue> {
        self.devices.get(device)?.output.as_ref()
    }

    /// The highest lease epoch seen.
    pub fn highest_epoch(&self) -> u64 {
        self.highest_epoch
    }

    /// Stops the agent and hands back the driver and the disk.
    pub fn into_parts(self) -> (D, S) {
        (self.driver, self.store)
    }

    fn save(&mut self) -> Result<(), StoreError> {
        let devices = self
            .devices
            .iter()
            .map(|(id, device)| DeviceState {
                device_id: id.as_str().to_owned(),
                applied_epoch: device.applied.map(|a| a.epoch),
                applied_sequence: device.applied.map(|a| a.sequence),
                output: device.output.clone(),
                controller_rejection: device.rejection.clone(),
                pending_output: device.pending.clone(),
            })
            .collect();
        let state = AgentState {
            highest_epoch: self.highest_epoch,
            devices,
        };
        self.store.save(state.encode_to_vec().into())
    }
}
