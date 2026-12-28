//! Field gateway, the tier between a site's core and its field processors (ADR 0004).
//!
//! What belongs here: field processor sessions, per-device authorisation, the check that a
//! command is complete before it leaves the site, and relaying reports back to the core.
//!
//! What does not: control authority. A gateway delivers for whichever site holds the lease
//! and never decides whether a command is current. The field processor does.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::field::{AckResult, Command, CommandAck, StateReport, Telemetry};
use caudalis_proto::share::{HoldAnswer, HoldRequest};
use caudalis_proto::sign::FieldSigns;
use caudalis_proto::{DeviceId, FieldProcessorId, Uptime};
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

/// How long to go by an answer that said who drives a device. Longer than any right lasts (ADR 0022).
const HELD_FOR: Duration = Duration::from_secs(90);

/// Who drives a device that several could drive, from the last answer that named it.
#[derive(Clone, Debug)]
struct Holder {
    field: FieldProcessorId,
    /// The later one counts.
    term: (u64, u64),
    heard_at: Uptime,
}

/// The field gateway of one node.
#[derive(Clone, Debug)]
pub struct Gateway {
    /// Where each device belongs.
    routes: Routes,
    /// Where it is, if somebody has said so lately.
    holders: BTreeMap<DeviceId, Holder>,
    /// The latest session of each field processor that has one.
    sessions: BTreeMap<FieldProcessorId, SessionId>,
}

/// The routes to signs that other routes lack or have elsewhere. A node goes on with these until
/// it knows that nobody holds the sign, because it may have to release what an operator or a plan
/// has set there, also after a takeover (spec 011, A8).
pub fn to_keep(before: &Routes, after: &Routes, signs: &BTreeSet<DeviceId>) -> Routes {
    let lost = before
        .iter()
        .filter(|(id, field)| signs.contains(*id) && after.get(*id) != Some(field));
    lost.map(|(id, field)| (id.clone(), field.clone()))
        .collect()
}

impl Gateway {
    /// Creates a gateway that serves the given devices.
    pub fn new(routes: Routes) -> Self {
        Self {
            routes,
            holders: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }

    /// Names the real sender of a question about what it may drive.
    pub fn relay_hold(&self, from: &FieldProcessorId, mut request: HoldRequest) -> HoldRequest {
        from.as_str().clone_into(&mut request.field_processor_id);
        request
    }

    /// The node in control says what a field processor may drive. From now on that one speaks for
    /// these devices, and commands for them go there. Returns whether it has a session here.
    pub fn on_held(&mut self, now: Uptime, answer: &HoldAnswer) -> Option<FieldProcessorId> {
        let field = FieldProcessorId::new(&answer.field_processor_id);
        for holding in answer.grants.iter().filter_map(|g| g.holding.as_ref()) {
            let term = holding.term.unwrap_or_default();
            let term = (term.epoch, term.sequence);
            let device = DeviceId::new(&holding.device_id);
            let known = self.holders.get(&device);
            if known.is_none_or(|known| known.term <= term) {
                let holder = Holder {
                    field: field.clone(),
                    term,
                    heard_at: now,
                };
                self.holders.insert(device, holder);
            }
        }
        self.sessions.contains_key(&field).then_some(field)
    }

    /// Forgets holders of whom nobody has spoken for longer than a right lasts.
    pub fn on_tick(&mut self, now: Uptime) {
        self.holders
            .retain(|_, holder| now.since(holder.heard_at) < HELD_FOR);
    }

    /// The field processor that drives a device of the road.
    pub fn owner(&self, device: &str) -> Option<&FieldProcessorId> {
        let home = self.routes.get(device)?;
        let holder = self.holders.get(device);
        Some(holder.map_or(home, |holder| &holder.field))
    }

    /// Takes other routes. They must include those that [`to_keep`] names.
    pub fn load(&mut self, routes: Routes) {
        self.routes = routes;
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
                warn!(device = %command.device_id, epoch = command.epoch, sequence = command.sequence, %missing, "command refused at the gateway");
                return Delivery::Refuse(command.ack(AckResult::Malformed, missing.to_string()));
            }
        };
        match self.owner(header.device.as_str()) {
            Some(field) if self.sessions.contains_key(field) => Delivery::Forward(field.clone()),
            Some(_) => Delivery::NoSession,
            None => {
                warn!(device = %header.device, epoch = header.epoch, sequence = header.sequence, "no route to device");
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
        self.owner(device) == Some(from)
    }

    /// Whether some node may know that this device is on this field processor, though this one need not.
    fn may_own(&self, from: &FieldProcessorId, device: &str) -> bool {
        self.owner(device).is_none_or(|owner| owner == from)
    }

    /// One line however many there were, so that a field processor cannot flood the log.
    fn dropped(from: &FieldProcessorId, count: usize) {
        if count > 0 {
            warn!(field_processor = %from, count, "reports for devices it does not own");
        }
    }

    /// Names the real sender of what the signs of a field processor are, and keeps those that no other has.
    pub fn relay_signs(&self, from: &FieldProcessorId, mut signs: FieldSigns) -> FieldSigns {
        from.as_str().clone_into(&mut signs.field_processor_id);
        signs
            .signs
            .retain(|link| self.may_own(from, &link.device_id));
        signs
    }

    /// Keeps the signs that the sender may speak for. A node of this site has passed it on.
    pub fn filter_signs(&self, mut signs: FieldSigns) -> FieldSigns {
        let from = &FieldProcessorId::new(&signs.field_processor_id);
        signs.signs.retain(|link| self.owns(from, &link.device_id));
        signs
    }

    /// Prepares a report for the nodes of this site, which look at it with
    /// [`filter_report`](Self::filter_report). They may know signs that this one does not, because
    /// nodes take another version of the road at different moments. So it keeps those that nobody
    /// has here, but none that another field processor has. It names the real sender.
    pub fn relay_report(&self, from: &FieldProcessorId, mut report: StateReport) -> StateReport {
        from.as_str().clone_into(&mut report.field_processor_id);
        let all = report.devices.len();
        report
            .devices
            .retain(|device| self.may_own(from, &device.device_id));
        Self::dropped(from, all - report.devices.len());
        report
    }

    /// The same for measurements and what signs have shown.
    pub fn relay_telemetry(&self, from: &FieldProcessorId, mut telemetry: Telemetry) -> Telemetry {
        from.as_str().clone_into(&mut telemetry.field_processor_id);
        let all = telemetry.measurements.len() + telemetry.shown.len();
        telemetry
            .measurements
            .retain(|measured| self.may_own(from, &measured.station_id));
        telemetry
            .shown
            .retain(|shown| self.may_own(from, &shown.device_id));
        Self::dropped(
            from,
            all - telemetry.measurements.len() - telemetry.shown.len(),
        );
        telemetry
    }

    /// Keeps the measurements and signs that the sender may speak for. A node of this site has passed
    /// it on, and vouches for who that is.
    pub fn filter_telemetry(&self, mut telemetry: Telemetry) -> Telemetry {
        let from = &FieldProcessorId::new(&telemetry.field_processor_id);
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

    /// Keeps the parts of a report that the sender may speak for. A node of this site has passed it
    /// on, and vouches for who that is.
    pub fn filter_report(&self, mut report: StateReport) -> StateReport {
        let from = &FieldProcessorId::new(&report.field_processor_id);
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
    fn inv_18_the_way_to_a_sign_is_kept() {
        let mut gateway = gateway();
        let to = |field: &str| Delivery::Forward(field.into());
        let signs = ["s1", "s2", "s3"].map(DeviceId::new).into();
        // s1 stays, s2 moves, s3 never was there, and what is no sign needs no keeping.
        let mut before = gateway.routes().clone();
        before.insert("d1".into(), "fp1".into());
        let mut routes = Routes::from([("s1".into(), "fp1".into()), ("s2".into(), "fp1".into())]);
        let kept = to_keep(&before, &routes, &signs);
        assert_eq!(kept, Routes::from([("s2".into(), "fp2".into())]));
        routes.extend(kept);
        gateway.load(routes);
        assert_eq!(gateway.on_command(&command("s2")), to("fp2"));
        assert!(gateway.authorises(&"fp2".into(), "s2"));
        assert!(!gateway.authorises(&"fp1".into(), "s2"));
        // Without it, and the sessions go on.
        gateway.load(Routes::from([("s1".into(), "fp1".into())]));
        let ack = refusal(gateway.on_command(&command("s2")));
        assert_eq!(ack.result(), AckResult::UnknownDevice);
        assert_eq!(gateway.on_command(&command("s1")), to("fp1"));
    }

    /// ADR 0022: a device follows its holder, and the later term counts, in whatever order they come.
    #[test]
    fn inv_08_commands_go_to_whoever_has_the_device_now() {
        use caudalis_proto::share::{Grant, Holding, Term};
        let answer = |field: &str, sequence, device: &str| HoldAnswer {
            field_processor_id: field.into(),
            grants: vec![Grant {
                holding: Some(Holding {
                    device_id: device.into(),
                    term: Some(Term { epoch: 2, sequence }),
                }),
                slots: None,
            }],
            ..HoldAnswer::default()
        };
        let at = Uptime::from_millis;
        let mut gateway = gateway();
        let to = |field: &str| Delivery::Forward(field.into());
        assert_eq!(
            gateway.on_held(at(0), &answer("fp1", 5, "s2")),
            Some("fp1".into())
        );
        assert_eq!(gateway.on_command(&command("s2")), to("fp1"));
        assert!(gateway.authorises(&"fp1".into(), "s2"));
        assert!(!gateway.authorises(&"fp2".into(), "s2"));
        gateway.on_held(at(1), &answer("fp2", 4, "s2"));
        assert_eq!(gateway.on_command(&command("s2")), to("fp1"));
        // One without a session here is noted all the same.
        assert_eq!(gateway.on_held(at(2), &answer("fp3", 6, "s2")), None);
        assert_eq!(gateway.on_command(&command("s2")), Delivery::NoSession);
        // Nobody can add a device to the road.
        gateway.on_held(at(2), &answer("fp1", 6, "s9"));
        assert!(!gateway.authorises(&"fp1".into(), "s9"));
        gateway.on_tick(at(90_001));
        assert_eq!(gateway.on_command(&command("s2")), Delivery::NoSession);
        gateway.on_tick(at(90_002));
        assert_eq!(gateway.on_command(&command("s2")), to("fp2"));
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
            devices: vec![about("s1"), about("s2"), about("s3")],
            ..StateReport::default()
        };
        // Another node of the site may know s3.
        let relayed = gateway().relay_report(&"fp1".into(), report);
        assert_eq!(relayed.field_processor_id, "fp1");
        assert_eq!(relayed.devices, [about("s1"), about("s3")]);
        assert_eq!(gateway().filter_report(relayed).devices, [about("s1")]);
        // A node that knows less has passed this on.
        let report = StateReport {
            field_processor_id: "fp1".into(),
            devices: vec![about("s1"), about("s2")],
            ..StateReport::default()
        };
        assert_eq!(gateway().filter_report(report).devices, [about("s1")]);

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
            measurements: vec![measured("s1"), measured("s2"), measured("s3")],
            shown: vec![shown("s3"), shown("s2"), shown("s1")],
            boot: 1,
            sent_at_ms: 0,
        };
        let relayed = gateway().relay_telemetry(&"fp1".into(), telemetry.clone());
        assert_eq!(relayed.field_processor_id, "fp1");
        assert_eq!(relayed.measurements, [measured("s1"), measured("s3")]);
        assert_eq!(relayed.shown, [shown("s3"), shown("s1")]);
        let telemetry = Telemetry {
            field_processor_id: "fp1".into(),
            ..telemetry
        };
        let kept = gateway().filter_telemetry(telemetry);
        assert_eq!(kept.measurements, [measured("s1")]);
        assert_eq!(kept.shown, [shown("s1")]);
    }
}
