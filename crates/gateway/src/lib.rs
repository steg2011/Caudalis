//! Field gateway, the tier between a site's core and its field processors (ADR 0004).
//!
//! What belongs here: field processor sessions, per-device authorisation, the check that a
//! command is complete before it leaves the site, and relaying reports back to the core.
//!
//! What does not: control authority. A gateway delivers for whichever site holds the lease
//! and never decides whether a command is current. The field processor does.

use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::field::{AckResult, Command, CommandAck, StateReport, Telemetry};
use caudalis_proto::{DeviceId, FieldProcessorId};
use tracing::warn;

/// Which field processor each device is wired to, detector stations included.
pub type Routes = BTreeMap<DeviceId, FieldProcessorId>;

/// What to do with a command from the core.
#[derive(Clone, Debug, PartialEq)]
pub enum Delivery {
    /// Send it to this field processor.
    Forward(FieldProcessorId),
    /// The field processor has no session with this node. Say nothing: its sessions are
    /// with other nodes, and they have the command too.
    NoSession,
    /// The command is no good. Return this reply to the core.
    Refuse(CommandAck),
}

/// Identifies one connection of a field processor to this node. Never used again, not even
/// by the same field processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(pub u64);

/// The field gateway of one node.
#[derive(Clone, Debug)]
pub struct Gateway {
    routes: Routes,
    /// The latest session of each field processor that has one.
    sessions: BTreeMap<FieldProcessorId, SessionId>,
}

impl Gateway {
    /// Creates a gateway that serves the given devices.
    pub fn new(routes: Routes) -> Self {
        Self {
            routes,
            sessions: BTreeMap::new(),
        }
    }

    /// Takes other routes. They must have those of the other site's road model too, because this
    /// node has to release what the other site has set, after a takeover (spec 011, A8).
    ///
    /// Refuses if one of the signs in use would have no route any more, and names them all.
    pub fn load(
        &mut self,
        routes: Routes,
        in_use: &BTreeSet<DeviceId>,
    ) -> Result<(), BTreeSet<DeviceId>> {
        let lost = self.would_lose(&routes, in_use);
        if !lost.is_empty() {
            return Err(lost);
        }
        self.routes = routes;
        Ok(())
    }

    /// The signs in use that would have no route any more.
    pub fn would_lose(&self, routes: &Routes, in_use: &BTreeSet<DeviceId>) -> BTreeSet<DeviceId> {
        let lost = |id: &&DeviceId| self.routes.contains_key(*id) && !routes.contains_key(*id);
        in_use.iter().filter(lost).cloned().collect()
    }

    /// Which field processor each device is wired to.
    pub fn routes(&self) -> &Routes {
        &self.routes
    }

    /// A field processor has opened a session with this node.
    pub fn on_connect(&mut self, field: FieldProcessorId, session: SessionId) {
        self.sessions.insert(field, session);
    }

    /// A field processor's session with this node has ended.
    ///
    /// A server can take a while to notice that a connection is dead. By then the field
    /// processor may have a new session, which this must leave alone.
    pub fn on_disconnect(&mut self, field: &FieldProcessorId, session: SessionId) {
        if self.sessions.get(field) == Some(&session) {
            self.sessions.remove(field);
        }
    }

    /// Checks a command from the core and finds the field processor to send it to.
    ///
    /// A command with a required field missing goes no further (INV-03).
    pub fn on_command(&self, command: &Command) -> Delivery {
        let header = match command.header() {
            Ok(header) => header,
            Err(missing) => {
                warn!(device = %command.device_id, %missing, "command refused at the gateway");
                return Delivery::Refuse(command.ack(AckResult::Malformed, missing.to_string()));
            }
        };
        match self.routes.get(&header.device) {
            Some(field) if self.sessions.contains_key(field) => Delivery::Forward(field.clone()),
            Some(_) => Delivery::NoSession,
            None => {
                warn!(device = %header.device, epoch = header.epoch, "no route to device");
                Delivery::Refuse(command.ack(AckResult::UnknownDevice, "no route"))
            }
        }
    }

    /// May this field processor speak for this device?
    ///
    /// Field processors are in the lower-trust zone, so a report is relayed to the core
    /// only if this returns true (ADR 0004).
    pub fn authorises(&self, from: &FieldProcessorId, device: &str) -> bool {
        let allowed = self.owns(from, device);
        if !allowed {
            warn!(field_processor = %from, device, "report for a device it does not own");
        }
        allowed
    }

    fn owns(&self, from: &FieldProcessorId, device: &str) -> bool {
        self.routes.get(device) == Some(from)
    }

    /// One line however many there were, so that a field processor cannot flood the log.
    fn dropped(from: &FieldProcessorId, count: usize) {
        if count > 0 {
            warn!(field_processor = %from, count, "reports for devices it does not own");
        }
    }

    /// Keeps the measurements and signs that the sender may speak for.
    pub fn filter_telemetry(&self, from: &FieldProcessorId, mut telemetry: Telemetry) -> Telemetry {
        from.as_str().clone_into(&mut telemetry.field_processor_id);
        let measurements = &mut telemetry.measurements;
        let all = measurements.len();
        measurements.retain(|measured| self.owns(from, &measured.station_id));
        Self::dropped(from, all - measurements.len());
        let all = telemetry.shown.len();
        telemetry
            .shown
            .retain(|shown| self.owns(from, &shown.device_id));
        Self::dropped(from, all - telemetry.shown.len());
        telemetry
    }

    /// Keeps the parts of a report that the sender may speak for.
    pub fn filter_report(&self, from: &FieldProcessorId, mut report: StateReport) -> StateReport {
        from.as_str().clone_into(&mut report.field_processor_id);
        let all = report.devices.len();
        report
            .devices
            .retain(|device| self.owns(from, &device.device_id));
        Self::dropped(from, all - report.devices.len());
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caudalis_proto::field::output_value::Value;
    use caudalis_proto::field::{DeviceReport, Measurement, Shown, SourceClass};

    fn gateway() -> Gateway {
        let routes = [("s1", "fp1"), ("s2", "fp2")];
        let routes = routes.map(|(device, field)| (device.into(), field.into()));
        let mut gateway = Gateway::new(Routes::from(routes));
        gateway.on_connect("fp1".into(), SessionId(1));
        gateway.on_connect("fp2".into(), SessionId(2));
        gateway
    }

    fn refusal(delivery: Delivery) -> CommandAck {
        match delivery {
            Delivery::Refuse(ack) => ack,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn command(device: &str) -> Command {
        Command {
            device_id: device.into(),
            epoch: Some(4),
            sequence: Some(2),
            expires_at_ms: Some(10),
            source_class: Some(SourceClass::Operator.into()),
            value: Some(Value::SpeedKmh(80).into()),
            ..Command::default()
        }
    }

    #[test]
    fn routes_to_the_field_processor_that_has_the_device() {
        let to_fp2 = Delivery::Forward("fp2".into());
        assert_eq!(gateway().on_command(&command("s2")), to_fp2);
        let ack = refusal(gateway().on_command(&command("s3")));
        assert_eq!(ack.result(), AckResult::UnknownDevice);
    }

    #[test]
    fn inv_18_a_sign_in_use_keeps_its_route() {
        let mut gateway = gateway();
        let without = Routes::from([("s1".into(), "fp1".into()), ("s4".into(), "fp4".into())]);
        // Nobody ever had a route to s9, so none is lost.
        let used = BTreeSet::from(["s1".into(), "s2".into(), "s9".into()]);
        let refused = gateway.load(without.clone(), &used);
        assert_eq!(refused, Err(BTreeSet::from(["s2".into()])));
        let to_fp2 = Delivery::Forward("fp2".into());
        assert_eq!(gateway.on_command(&command("s2")), to_fp2);
        assert!(gateway.load(without.clone(), &["s1".into()].into()).is_ok());
        assert_eq!(gateway.routes(), &without);
        let ack = refusal(gateway.on_command(&command("s2")));
        assert_eq!(ack.result(), AckResult::UnknownDevice);
        assert!(!gateway.authorises(&"fp2".into(), "s2"));
        // The sessions go on.
        let to_fp1 = Delivery::Forward("fp1".into());
        assert_eq!(gateway.on_command(&command("s1")), to_fp1);
    }

    #[test]
    fn says_nothing_without_a_session() {
        let mut gateway = gateway();
        gateway.on_disconnect(&"fp2".into(), SessionId(2));
        assert_eq!(gateway.on_command(&command("s2")), Delivery::NoSession);
        gateway.on_connect("fp2".into(), SessionId(3));
        assert_ne!(gateway.on_command(&command("s2")), Delivery::NoSession);
    }

    #[test]
    fn a_late_disconnect_leaves_the_new_session_alone() {
        let mut gateway = gateway();
        gateway.on_connect("fp2".into(), SessionId(3));
        gateway.on_disconnect(&"fp2".into(), SessionId(2));
        let to_fp2 = Delivery::Forward("fp2".into());
        assert_eq!(gateway.on_command(&command("s2")), to_fp2);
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
            let ack = refusal(gateway().on_command(&command));
            assert_eq!(ack.result(), AckResult::Malformed);
            assert!(ack.detail.contains(field), "{}", ack.detail);
        }
    }

    #[test]
    fn a_field_processor_speaks_only_for_its_own_devices() {
        assert!(gateway().authorises(&"fp1".into(), "s1"));
        assert!(!gateway().authorises(&"fp1".into(), "s2"));
        assert!(!gateway().authorises(&"fp1".into(), "s3"));

        let about = |device: &str| DeviceReport {
            device_id: device.into(),
            ..DeviceReport::default()
        };
        let report = StateReport {
            field_processor_id: "fp2".into(),
            devices: vec![about("s1"), about("s2")],
            ..StateReport::default()
        };
        let kept = gateway().filter_report(&"fp1".into(), report);
        assert_eq!(kept.field_processor_id, "fp1");
        assert_eq!(kept.devices, [about("s1")]);

        // INV-21: nor measure for another's detector.
        let measured = |station: &str| Measurement {
            station_id: station.into(),
            ..Measurement::default()
        };
        let shown = |sign: &str| Shown {
            device_id: sign.into(),
            ..Shown::default()
        };
        let telemetry = Telemetry {
            field_processor_id: "fp2".into(),
            measurements: vec![measured("s1"), measured("s2")],
            shown: vec![shown("s2"), shown("s1")],
            boot: 1,
        };
        let kept = gateway().filter_telemetry(&"fp1".into(), telemetry);
        assert_eq!(kept.field_processor_id, "fp1");
        assert_eq!(kept.measurements, [measured("s1")]);
        assert_eq!(kept.shown, [shown("s1")]);
    }
}
