use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::field::OutputValue;
use caudalis_proto::plugin::{DriverStatus, Show, Shown};
use caudalis_proto::{DeviceId, Uptime};
use tracing::{info, warn};

use crate::ControllerRejection;

/// A driver that has said nothing for this long is gone.
const DRIVER_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a driver may take for one request (spec 007, A3).
const ANSWER_WITHIN: Duration = Duration::from_millis(300);
/// After this long, a request that no status has mentioned was lost.
const LOST_AFTER: Duration = Duration::from_secs(1);
/// How long to leave a sign alone that could not be corrected. Doubles each time.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// What to do to have a sign show something.
#[derive(Clone, Debug, PartialEq)]
pub enum DriverStep {
    /// Nothing. It shows that already.
    Shown,
    /// Send this, and wait this long for the answer.
    Ask(Show, Duration),
    /// The driver cannot be asked. Says why.
    Unreachable(&'static str),
}

/// What an answer is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Answered {
    /// The request that the agent waits for.
    Asked,
    /// A correction. The next one, if any, can be sent.
    Correction(Option<(DeviceId, Show)>),
    /// Nothing that anybody waits for.
    Nothing,
}

#[derive(Clone, Debug, Default)]
struct Sign {
    /// What it should show: what the agent believes that it shows.
    due: Option<OutputValue>,
    /// What the driver's last status or answer says.
    shows: Option<OutputValue>,
    /// The last request that was sent for it.
    request: u64,
    healthy: bool,
    /// How often it could not be corrected, and when to try again.
    failures: u32,
    next_try: Uptime,
}

impl Sign {
    fn right(&self) -> bool {
        self.due.is_some() && self.shows == self.due
    }

    fn leave_alone(&mut self, now: Uptime) {
        let pause = FIRST_PAUSE * 2u32.saturating_pow(self.failures.min(8));
        self.next_try = now + pause.min(LONGEST_PAUSE);
        self.failures = self.failures.saturating_add(1);
    }

    fn try_soon(&mut self) {
        (self.failures, self.next_try) = (0, Uptime::default());
    }
}

/// A request on its way.
#[derive(Clone, Debug)]
struct Sent {
    request: u64,
    device: DeviceId,
    value: OutputValue,
    at: Uptime,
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
    /// The number of the last request, and when it was sent.
    requests: u64,
    sent_at: Uptime,
    /// What the agent waits for. Meanwhile a status says nothing that counts: it may have
    /// been sent before the answer or after it, and the agent does not know the answer yet.
    asked: Option<Sent>,
    /// One at a time, so that a command never waits behind more than one.
    correcting: Option<Sent>,
    /// The last status.
    heard_at: Option<Uptime>,
    /// It has missed an answer since its last status.
    silent: bool,
}

impl DriverLink {
    /// Starts without having heard from the driver. `agent` must be random, and different for
    /// each driver.
    pub fn new(agent: u64, devices: impl IntoIterator<Item = DeviceId>) -> Self {
        let signs = devices.into_iter().map(|id| (id, Sign::default()));
        Self {
            agent,
            signs: signs.collect(),
            requests: 0,
            sent_at: Uptime::default(),
            asked: None,
            correcting: None,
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
        self.up(now) && sign.is_some_and(|sign| sign.healthy && sign.right())
    }

    /// The sign should show this, whatever became of it when it was asked. The driver need not
    /// run yet.
    pub fn expect(&mut self, device: &DeviceId, value: &OutputValue) {
        if let Some(sign) = self.signs.get_mut(device)
            && sign.due.as_ref() != Some(value)
        {
            sign.due = Some(value.clone());
            sign.try_soon();
        }
    }

    /// The agent does not look after a sign any more. It is not corrected from here on.
    pub fn leave(&mut self, device: &DeviceId) {
        if let Some(sign) = self.signs.get_mut(device) {
            *sign = Sign::default();
        }
    }

    /// Marks this run of the agent.
    pub fn agent(&self) -> u64 {
        self.agent
    }

    /// The agent wants a sign to show a value.
    pub fn show(&mut self, now: Uptime, device: &DeviceId, value: &OutputValue) -> DriverStep {
        let up = self.up(now);
        let Some(sign) = self.signs.get_mut(device) else {
            return DriverStep::Unreachable("the driver does not have this device");
        };
        if !up {
            return DriverStep::Unreachable("the driver is not running");
        }
        if self.silent {
            return DriverStep::Unreachable("the driver does not answer");
        }
        if sign.shows.as_ref() == Some(value) {
            sign.due = Some(value.clone());
            sign.try_soon();
            return DriverStep::Shown;
        }
        let correcting = self.correcting.as_ref();
        let ahead = correcting.is_some_and(|sent| now.since(sent.at) < ANSWER_WITHIN);
        let within = ANSWER_WITHIN * if ahead { 2 } else { 1 };
        let request = self.request(now, device, value);
        self.asked = Some(Sent {
            request: request.request,
            device: device.clone(),
            value: value.clone(),
            at: now,
        });
        DriverStep::Ask(request, within)
    }

    fn request(&mut self, now: Uptime, device: &DeviceId, value: &OutputValue) -> Show {
        self.requests += 1;
        self.sent_at = now;
        if let Some(sign) = self.signs.get_mut(device) {
            sign.request = self.requests;
        }
        Show {
            request: self.requests,
            agent: self.agent,
            value: Some(value.clone()),
        }
    }

    /// An answer has come, and is about this. One to the agent's own request must be handed
    /// to [`DriverLink::finish`].
    pub fn on_answer(&mut self, now: Uptime, answer: &Shown) -> Answered {
        let is = |sent: &Sent| (self.agent, sent.request) == (answer.agent, answer.request);
        if self.asked.as_ref().is_some_and(is) {
            return Answered::Asked;
        }
        let Some(sent) = self.correcting.take_if(|sent| is(sent)) else {
            return Answered::Nothing;
        };
        if let Some(sign) = self.signs.get_mut(&sent.device) {
            if answer.refusal.is_empty() {
                // Something else may be due by now. And if a later request timed out, it may have been
                // carried out, so the next status has to tell.
                if sign.request == sent.request {
                    sign.shows = Some(sent.value);
                }
                sign.try_soon();
            } else {
                warn!(device = %sent.device, reason = answer.refusal, "the sign cannot be corrected");
                sign.leave_alone(now);
            }
        }
        Answered::Correction(self.next_correction(now))
    }

    /// The answer to the request that the agent has waited for, or `None` if it did not come
    /// in time. What this returns is what the agent is to believe.
    pub fn finish(
        &mut self,
        value: &OutputValue,
        answer: Option<&Shown>,
    ) -> Result<(), ControllerRejection> {
        let sent = self.asked.take();
        let device = sent.map(|sent| sent.device);
        let sign = device
            .as_ref()
            .and_then(|device| self.signs.get_mut(device));
        let Some(sign) = sign else {
            return Err(ControllerRejection::Unreachable("nothing was asked".into()));
        };
        match answer {
            Some(answer) if answer.refusal.is_empty() => {
                sign.due = Some(value.clone());
                sign.shows = Some(value.clone());
                sign.try_soon();
                Ok(())
            }
            Some(answer) => Err(ControllerRejection::Refused(answer.refusal.clone())),
            None => {
                warn!(?device, "the driver did not answer");
                // Nobody knows what it shows now.
                sign.shows = None;
                self.silent = true;
                Err(ControllerRejection::NoAnswer(
                    "the driver did not answer in time".into(),
                ))
            }
        }
    }

    /// The driver says how it is. Returns what to send so that a sign shows what it should.
    pub fn on_status(&mut self, now: Uptime, status: &DriverStatus) -> Option<(DeviceId, Show)> {
        if !self.up(now) {
            info!("driver connected");
        }
        self.heard_at = Some(now);
        if self.asked.is_some() {
            return None;
        }
        self.silent = false;
        // It may have been sent before the last request was carried out. Then it says nothing
        // about now, unless the request was lost.
        let current = (status.agent, status.request) == (self.agent, self.requests);
        let lost = now.since(self.sent_at) >= LOST_AFTER;
        if !(current || lost || self.requests == 0) {
            return None;
        }
        if let Some(sent) = self.correcting.take()
            && let Some(sign) = self.signs.get_mut(&sent.device)
        {
            // Its answer was lost, or the request.
            sign.leave_alone(now);
        }
        for (device, sign) in &mut self.signs {
            let mut signs = status.signs.iter();
            let said = signs.find(|sign| sign.device_id == device.as_str());
            sign.healthy = said.is_some_and(|said| said.healthy);
            sign.shows = said.and_then(|said| said.shows.clone());
            if sign.right() {
                sign.try_soon();
            }
        }
        self.next_correction(now)
    }

    /// One sign at a time, the one that has waited longest first.
    fn next_correction(&mut self, now: Uptime) -> Option<(DeviceId, Show)> {
        if self.asked.is_some() || self.correcting.is_some() {
            return None;
        }
        let wrong = self.signs.iter_mut();
        let wrong = wrong.filter(|(_, sign)| sign.due.is_some() && !sign.right());
        let (device, sign) = wrong
            .filter(|(_, sign)| sign.next_try <= now)
            .min_by_key(|(_, sign)| sign.next_try)?;
        let (device, due) = (device.clone(), sign.due.clone()?);
        warn!(%device, "the sign shows something else; correcting it");
        // Until the answer comes, nobody knows what it shows.
        sign.shows = None;
        let show = self.request(now, &device, &due);
        self.correcting = Some(Sent {
            request: show.request,
            device: device.clone(),
            value: due,
            at: now,
        });
        Some((device, show))
    }
}
