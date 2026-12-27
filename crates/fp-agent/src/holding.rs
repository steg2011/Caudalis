use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use caudalis_proto::field::DeviceReport;
use caudalis_proto::share::{HoldAnswer, Holding, LetGo, Term};
use caudalis_proto::{DeviceId, Uptime};

use crate::Applied;

/// How often to ask whether it may go on, and how soon again while there is no answer (spec 042, A2).
const ASK_EVERY: Duration = Duration::from_secs(5);
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// How many questions may be on their way. An answer to an older one would have run out by then.
const REMEMBERED: usize = 90;

pub(crate) fn term_of(term: Option<&Term>) -> Applied {
    let term = term.copied().unwrap_or_default();
    Applied {
        epoch: term.epoch,
        sequence: term.sequence,
    }
}

pub(crate) fn holding(device: &DeviceId, term: Applied) -> Holding {
    Holding {
        device_id: device.as_str().to_owned(),
        term: Some(Term {
            epoch: term.epoch,
            sequence: term.sequence,
        }),
    }
}

/// The right to drive devices that other field processors could drive too (ADR 0022). It does no I/O.
///
/// Whoever has a device listed here and not held must not touch it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Rights {
    shared: BTreeSet<DeviceId>,
    held: BTreeSet<DeviceId>,
    /// When the right to all that is held runs out.
    until: Uptime,
    /// The questions that have been asked, and when.
    asked: VecDeque<(u64, Uptime)>,
    requests: u64,
    /// Epoch and number of the last answer that counted.
    answered: (u64, u64),
    ask_at: Uptime,
    /// What it gave back, and the question that first said so.
    let_go: BTreeMap<DeviceId, (u64, LetGo)>,
}

impl Rights {
    pub fn new(shared: BTreeSet<DeviceId>) -> Self {
        Self {
            shared,
            ..Self::default()
        }
    }

    pub fn shared(&self) -> &BTreeSet<DeviceId> {
        &self.shared
    }

    pub fn held(&self) -> &BTreeSet<DeviceId> {
        &self.held
    }

    /// Another field processor may be driving it.
    pub fn away(&self, device: &DeviceId) -> bool {
        self.shared.contains(device) && !self.held.contains(device)
    }

    /// Takes what is held once the right to it has run out.
    pub fn lapsed(&mut self, now: Uptime) -> BTreeSet<DeviceId> {
        if self.held.is_empty() || now < self.until {
            return BTreeSet::new();
        }
        self.ask_at = now;
        // An answer to an earlier question does not bring them back: that question said that it had them.
        self.asked.clear();
        std::mem::take(&mut self.held)
    }

    pub fn ask_now(&mut self, now: Uptime) {
        self.ask_at = now;
    }

    /// The number of the next question, if it is time for one.
    pub fn ask(&mut self, now: Uptime) -> Option<u64> {
        if self.shared.is_empty() || now < self.ask_at {
            return None;
        }
        self.requests += 1;
        // An answer puts it off.
        self.ask_at = now + ASK_AGAIN;
        self.asked.push_back((self.requests, now));
        if self.asked.len() > REMEMBERED {
            self.asked.pop_front();
        }
        Some(self.requests)
    }

    pub fn told(&self) -> Vec<LetGo> {
        self.let_go.values().map(|(_, gone)| gone.clone()).collect()
    }

    /// Until when an answer counts. `None` if it does not, because it is late or another one has come.
    pub fn counts(&self, now: Uptime, answer: &HoldAnswer) -> Option<Uptime> {
        let mut asked = self.asked.iter();
        let (_, at) = asked.find(|(request, _)| *request == answer.request)?;
        let until = *at + Duration::from_millis(answer.lasts_ms.into());
        let newer = (answer.epoch, answer.request) > self.answered;
        (newer && now < until).then_some(until)
    }

    /// The answer has been carried out: these are held now.
    pub fn accept(
        &mut self,
        now: Uptime,
        answer: &HoldAnswer,
        until: Uptime,
        held: BTreeSet<DeviceId>,
    ) {
        self.answered = (answer.epoch, answer.request);
        self.asked.retain(|(request, _)| *request > answer.request);
        self.let_go
            .retain(|device, (since, _)| *since > answer.request && !held.contains(device));
        (self.held, self.until) = (held, until);
        if self.let_go.is_empty() {
            // It was asked for sooner because there was no answer.
            self.ask_at = self.ask_at.max(now + ASK_EVERY);
        }
    }

    /// It has stopped driving a device because the site wants it to. The next question says so, at once.
    pub fn give_back(
        &mut self,
        now: Uptime,
        device: &DeviceId,
        term: Applied,
        report: DeviceReport,
    ) {
        self.held.remove(device);
        self.ask_at = now;
        // The site may have answered later questions as well, before it could know of this.
        self.asked.clear();
        let gone = LetGo {
            holding: Some(holding(device, term)),
            report: Some(report),
        };
        self.let_go
            .insert(device.clone(), (self.requests + 1, gone));
    }
}
