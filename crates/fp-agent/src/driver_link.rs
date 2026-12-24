use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::field::OutputValue;
use caudalis_proto::plugin::{DriverStatus, Show, Shown};
use caudalis_proto::{DeviceId, Uptime};
use tracing::{info, warn};

/// A driver that has said nothing for this long is gone.
const DRIVER_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a correction may take before it is asked for again.
const CORRECT_AGAIN: Duration = Duration::from_secs(1);

/// What to do to have a sign show something.
#[derive(Clone, Debug, PartialEq)]
pub enum DriverStep {
    /// Nothing. It shows that already.
    Shown,
    /// Send this, and wait for the answer.
    Ask(Show),
    /// Do not ask. Says why.
    Refuse(&'static str),
}

#[derive(Clone, Debug, Default)]
struct Sign {
    /// What the agent believes that it shows, because the driver last said so.
    due: Option<OutputValue>,
    /// What the driver's last status or answer says.
    shows: Option<OutputValue>,
    healthy: bool,
}

/// The agent's side of one driver process (spec 007). It does no I/O.
///
/// The agent believes the answer it gets, or no answer. This sees to it that the sign comes
/// to show what the agent believes, whatever was lost on the way.
#[derive(Clone, Debug)]
pub struct DriverLink {
    /// Marks this run of the agent.
    agent: u64,
    signs: BTreeMap<DeviceId, Sign>,
    /// The number of the last request.
    requests: u64,
    asked_at: Uptime,
    /// The last status.
    heard_at: Option<Uptime>,
    /// It has missed an answer since its last status.
    silent: bool,
}

impl DriverLink {
    /// Starts without having heard from the driver. `agent` must be random.
    pub fn new(agent: u64, devices: impl IntoIterator<Item = DeviceId>) -> Self {
        let signs = devices.into_iter().map(|id| (id, Sign::default()));
        Self {
            agent,
            signs: signs.collect(),
            requests: 0,
            asked_at: Uptime::default(),
            heard_at: None,
            silent: false,
        }
    }

    /// Its devices.
    pub fn devices(&self) -> impl Iterator<Item = &DeviceId> {
        self.signs.keys()
    }

    /// Whether the driver runs, as far as is known.
    pub fn up(&self, now: Uptime) -> bool {
        self.heard_at
            .is_some_and(|at| now.since(at) < DRIVER_TIMEOUT)
    }

    /// Is the sign lit, answering, and showing what it should?
    pub fn healthy(&self, now: Uptime, device: &DeviceId) -> bool {
        let sign = self.signs.get(device);
        self.up(now) && sign.is_some_and(|sign| sign.healthy && sign.shows == sign.due)
    }

    /// The agent wants a sign to show a value.
    pub fn show(&mut self, now: Uptime, device: &DeviceId, value: &OutputValue) -> DriverStep {
        if !self.up(now) {
            return DriverStep::Refuse("the driver is not running");
        }
        if self.silent {
            return DriverStep::Refuse("the driver does not answer");
        }
        let Some(sign) = self.signs.get_mut(device) else {
            return DriverStep::Refuse("the driver does not have this device");
        };
        if sign.shows.as_ref() == Some(value) {
            sign.due = Some(value.clone());
            return DriverStep::Shown;
        }
        DriverStep::Ask(self.ask(now, value))
    }

    fn ask(&mut self, now: Uptime, value: &OutputValue) -> Show {
        self.requests += 1;
        self.asked_at = now;
        Show {
            request: self.requests,
            agent: self.agent,
            value: Some(value.clone()),
        }
    }

    /// The answer to the request for this value, or `None` if it did not come in time. What
    /// this returns is what the agent is to believe.
    pub fn answered(
        &mut self,
        device: &DeviceId,
        value: &OutputValue,
        answer: Option<&Shown>,
    ) -> Result<(), String> {
        let Some(sign) = self.signs.get_mut(device) else {
            return Err("the driver does not have this device".into());
        };
        match answer {
            Some(answer) if answer.refusal.is_empty() => {
                sign.due = Some(value.clone());
                sign.shows = Some(value.clone());
                Ok(())
            }
            Some(answer) => Err(answer.refusal.clone()),
            None => {
                warn!(%device, "the driver did not answer");
                // Nobody knows what it shows now.
                sign.shows = None;
                self.silent = true;
                Err("the driver did not answer".into())
            }
        }
    }

    /// Whether this answers that request.
    pub fn matches(request: &Show, answer: &Shown) -> bool {
        (request.agent, request.request) == (answer.agent, answer.request)
    }

    /// The driver says how it is. Returns what to send so that every sign shows what it
    /// should.
    pub fn on_status(&mut self, now: Uptime, status: &DriverStatus) -> Vec<(DeviceId, Show)> {
        if !self.up(now) {
            info!("driver connected");
        }
        self.heard_at = Some(now);
        self.silent = false;
        // It may have been sent before the last request was carried out. Then it says nothing
        // about now, unless the request was lost.
        let current = (status.agent, status.request) == (self.agent, self.requests);
        let lost = now.since(self.asked_at) >= CORRECT_AGAIN;
        if !(current || lost || self.requests == 0) {
            return Vec::new();
        }
        for (device, sign) in &mut self.signs {
            let mut signs = status.signs.iter();
            let said = signs.find(|sign| sign.device_id == device.as_str());
            sign.healthy = said.is_some_and(|said| said.healthy);
            sign.shows = said.and_then(|said| said.shows.clone());
        }
        let wrong = self.signs.iter().filter_map(|(device, sign)| {
            let due = sign.due.as_ref().filter(|_| sign.shows != sign.due)?;
            Some((device.clone(), due.clone()))
        });
        let mut corrections = Vec::new();
        for (device, due) in wrong.collect::<Vec<_>>() {
            warn!(%device, "the sign shows something else; correcting it");
            corrections.push((device, self.ask(now, &due)));
        }
        corrections
    }
}
