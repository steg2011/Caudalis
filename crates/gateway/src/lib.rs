//! Field gateway, the tier between a site's core and its field processors (ADR 0004).
//!
//! What belongs here: field processor sessions, per-device authorisation, the check that a
//! command is complete before it leaves the site, and relaying reports back to the core.
//!
//! What does not: control authority. A gateway delivers for whichever site holds the lease
//! and never decides whether a command is current. The field processor does.

use std::collections::BTreeMap;

use caudalis_proto::field::{AckResult, Command, CommandAck};
use caudalis_proto::{DeviceId, FieldProcessorId};
use tracing::warn;

/// Which field processor each device is wired to.
pub type Routes = BTreeMap<DeviceId, FieldProcessorId>;

/// The field gateway of one node.
#[derive(Clone, Debug)]
pub struct Gateway {
    routes: Routes,
}

impl Gateway {
    /// Creates a gateway that serves the given devices.
    pub fn new(routes: Routes) -> Self {
        Self { routes }
    }

    /// Checks a command from the core and finds the field processor to send it to.
    ///
    /// A command with a required field missing goes no further (INV-03). The error is the
    /// reply for the core.
    pub fn on_command(&self, command: &Command) -> Result<&FieldProcessorId, CommandAck> {
        let header = command.header().map_err(|missing| {
            warn!(device = %command.device_id, %missing, "command refused at the gateway");
            command.ack(AckResult::Malformed, missing.to_string())
        })?;
        self.routes.get(&header.device).ok_or_else(|| {
            warn!(device = %header.device, epoch = header.epoch, "no route to device");
            command.ack(AckResult::UnknownDevice, "no route")
        })
    }

    /// May this field processor speak for this device?
    ///
    /// Field processors are in the lower-trust zone, so a report is relayed to the core
    /// only if this returns true (ADR 0004).
    pub fn authorises(&self, from: &FieldProcessorId, device: &str) -> bool {
        let allowed = self.routes.get(device) == Some(from);
        if !allowed {
            warn!(field_processor = %from, device, "report for a device it does not own");
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caudalis_proto::field::SourceClass;
    use caudalis_proto::field::output_value::Value;

    fn gateway() -> Gateway {
        Gateway::new(Routes::from([
            ("s1".into(), "fp1".into()),
            ("s2".into(), "fp2".into()),
        ]))
    }

    fn command(device: &str) -> Command {
        Command {
            device_id: device.into(),
            epoch: Some(4),
            sequence: Some(2),
            expires_at_ms: Some(10),
            source_class: Some(SourceClass::Operator.into()),
            value: Some(Value::SpeedKmh(80).into()),
        }
    }

    #[test]
    fn routes_to_the_field_processor_that_has_the_device() {
        assert_eq!(gateway().on_command(&command("s2")), Ok(&"fp2".into()));
        let ack = gateway().on_command(&command("s3")).unwrap_err();
        assert_eq!(ack.result(), AckResult::UnknownDevice);
    }

    #[test]
    fn inv_03_incomplete_command_goes_no_further() {
        type Break = fn(&mut Command);
        let cases: [(&str, Break); 4] = [
            ("epoch", |c| c.epoch = None),
            ("sequence", |c| c.sequence = None),
            ("expiry", |c| c.expires_at_ms = None),
            ("source class", |c| c.source_class = None),
        ];
        for (field, break_it) in cases {
            let mut command = command("s1");
            break_it(&mut command);
            let ack = gateway().on_command(&command).unwrap_err();
            assert_eq!(ack.result(), AckResult::Malformed);
            assert!(ack.detail.contains(field), "{}", ack.detail);
        }
    }

    #[test]
    fn a_field_processor_speaks_only_for_its_own_devices() {
        assert!(gateway().authorises(&"fp1".into(), "s1"));
        assert!(!gateway().authorises(&"fp1".into(), "s2"));
        assert!(!gateway().authorises(&"fp1".into(), "s3"));
    }
}
