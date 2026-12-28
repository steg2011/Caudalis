use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, Link, LinkConfig, Tls, subject};
use caudalis_proto::field::OutputValue;
use caudalis_proto::plugin::{Attend, DriverStatus, Show, Shown, SignStatus};
use caudalis_proto::sign::{DriverSigns, SignLink};
use caudalis_proto::{DeviceId, Message};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};

use crate::Wire;

const STATUS_EVERY: Duration = Duration::from_millis(500);
/// How often to say what the signs are, in ticks of the status.
const LINKS_EVERY: u32 = 10;
const CAPACITY: usize = 256;

/// Why a controller did not show a value, for an operator to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

/// What a controller says about one of its signs.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    /// The sign.
    pub device: DeviceId,
    /// What it shows. `None` if it is dark or that is not known.
    pub shows: Option<OutputValue>,
    /// It answers and reports no fault.
    pub healthy: bool,
}

/// Drives the signs of one or more controllers. Written for each protocol.
///
/// The process may start and stop at any time. It must not touch a sign when it starts.
pub trait Driver {
    /// Has a sign show a value, and returns once the controller has done so. That may take
    /// 300 ms with everything around it, so give up after 200 ms.
    ///
    /// What the sign shows already must not blank it. After a refusal it must still show what
    /// it showed before.
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), Refused>;

    /// Every sign of this driver as its controller sees it. Called twice a second. Requests
    /// wait meanwhile, so return what is known and do not wait for a controller.
    fn signs(&mut self) -> Vec<Sign>;

    /// How the driver talks to each sign, and whether its controller answers (ADR 0024). Called every 5 s, and may be
    /// left out. Leave `device_id` empty in none, and `driver` in all.
    fn links(&mut self) -> Vec<SignLink> {
        Vec::new()
    }

    /// The field processor looks after these signs only, and another one may look after the others: leave their
    /// controllers alone, and give up any connection to them (ADR 0022). Called again whenever that changes.
    /// It is not called if the field processor looks after all, so begin with all of them.
    fn attend(&mut self, _devices: &BTreeSet<DeviceId>) {}
}

/// How long a field processor that has said what it looks after may be silent, before the driver takes it
/// for gone.
const ATTEND_WITHIN: Duration = Duration::from_secs(10);

/// Where a driver finds the bus of its cabinet.
#[derive(Clone, Debug)]
pub struct DriverConfig {
    /// Its name in the configuration of the field processor agent.
    pub name: String,
    /// The bus server of the cabinet, as `host:port`.
    pub server: String,
    /// How to prove that this is the driver. `None` only in a lab.
    pub tls: Option<Tls>,
}

/// Connects a driver to the bus of its cabinet. Runs for ever.
pub async fn run_driver(config: DriverConfig, clock: Arc<dyn Clock>, driver: impl Driver) {
    let (sender, inbox) = mpsc::channel(CAPACITY);
    let link = LinkConfig {
        id: 0,
        server: config.server,
        name: format!("driver {}", config.name),
        subjects: vec![
            subject::show(&config.name, "*"),
            subject::attend(&config.name),
        ],
        tls: config.tls,
    };
    let link = Link::open(link, clock, sender);
    let wire = Wire::new(move |subject, bytes| link.send(subject, bytes), inbox);
    info!(driver = config.name, "driver started");
    serve_driver(&config.name, wire, driver).await;
}

/// The same over any wire. Returns when that is closed.
pub async fn serve_driver(name: &str, mut wire: Wire, mut driver: impl Driver) {
    // The last request carried out.
    let mut done = (0, 0);
    // What the field processor looks after, once it has said so, and for how many ticks it has not since.
    let mut attended: Option<(BTreeSet<DeviceId>, Duration)> = None;
    let mut ticks = 0;
    let mut tick = tokio::time::interval(STATUS_EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let message = tokio::select! {
            // Requests first, so that the status follows them.
            biased;
            message = wire.inbox.recv() => message,
            _ = tick.tick() => {
                if let Some((devices, silent)) = &mut attended {
                    *silent += STATUS_EVERY;
                    if *silent > ATTEND_WITHIN && !devices.is_empty() {
                        warn!(driver = name, "the field processor is silent, so the controllers are left alone");
                        devices.clear();
                        driver.attend(devices);
                    }
                }
                let signs = driver.signs().into_iter().map(|sign| SignStatus {
                    device_id: sign.device.as_str().to_owned(),
                    shows: sign.shows,
                    healthy: sign.healthy,
                });
                let status = DriverStatus {
                    agent: done.0,
                    request: done.1,
                    signs: signs.collect(),
                };
                wire.send(subject::driver_status(name), &status);
                if ticks % LINKS_EVERY == 0 {
                    let signs = driver.links();
                    if !signs.is_empty() {
                        wire.send(subject::driver_signs(name), &DriverSigns { signs });
                    }
                }
                ticks += 1;
                continue;
            }
        };
        let Some(message) = message else {
            return;
        };
        if message.subject == subject::attend(name) {
            match Attend::decode(message.payload) {
                Ok(attend) => {
                    let devices = attend.device_ids.iter().map(DeviceId::new).collect();
                    let same = attended
                        .as_ref()
                        .is_some_and(|(known, _)| *known == devices);
                    if !same {
                        info!(
                            driver = name,
                            count = devices.len(),
                            "looks after these signs"
                        );
                        driver.attend(&devices);
                    }
                    attended = Some((devices, Duration::ZERO));
                }
                Err(error) => warn!(%error, "undecodable message"),
            }
            continue;
        }
        let Some((_, device)) = subject::driver_and_device(&message.subject) else {
            continue;
        };
        let device = DeviceId::new(device);
        let show = match Show::decode(message.payload) {
            Ok(show) => show,
            Err(error) => {
                warn!(%device, %error, "undecodable message");
                continue;
            }
        };
        let result = match &show.value {
            Some(value) => driver.show(&device, value),
            None => Err(Refused("there is no value to show".into())),
        };
        done = (show.agent, show.request);
        debug!(%device, request = show.request, ?result, "asked to show a value");
        // A refusal without a reason would pass for success.
        let refusal = match result {
            Ok(()) => String::new(),
            Err(Refused(reason)) if reason.is_empty() => "refused".into(),
            Err(Refused(reason)) => reason,
        };
        let shown = Shown {
            request: show.request,
            agent: show.agent,
            refusal,
        };
        wire.send(subject::shown(name, &device), &shown);
    }
}
