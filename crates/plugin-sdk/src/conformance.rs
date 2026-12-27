use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, Incoming, Link, LinkConfig, Tls, random, subject};
use caudalis_proto::field::OutputValue;
use caudalis_proto::plugin::{DriverStatus, Show, Shown};
use caudalis_proto::{DeviceId, Message};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

use crate::Wire;

/// How long the agent waits.
const ANSWER_WITHIN: Duration = Duration::from_millis(300);
/// A status is due every 500 ms, and a machine may be busy.
const STATUS_WITHIN: Duration = Duration::from_millis(1_000);

/// A sign of the driver, and values that it can show. They must differ.
#[derive(Clone, Debug)]
pub struct TestSign {
    /// The sign.
    pub device: DeviceId,
    /// Two things to show on it.
    pub values: [OutputValue; 2],
}

/// Checks a running driver against the contract, by showing values on its signs. The wire
/// must receive `driver.<name>.*.shown` and `driver.<name>.status`. Returns each rule that
/// it breaks.
pub async fn check_driver(name: &str, wire: Wire, signs: &[TestSign]) -> Vec<String> {
    let mut check = Check {
        name,
        wire,
        agent: 0,
        request: 0,
        broken: Vec::new(),
    };
    // The second time as an agent that has restarted.
    for _ in 0..2 {
        // Random, as that of an agent is.
        (check.agent, check.request) = (random(), 0);
        check.run(signs).await;
        if !check.broken.is_empty() {
            break;
        }
    }
    check.broken
}

/// The same over the bus. It needs the rights of the field processor agent there.
pub async fn check_driver_at(
    server: String,
    tls: Option<Tls>,
    name: &str,
    clock: Arc<dyn Clock>,
    signs: &[TestSign],
) -> Vec<String> {
    let (sender, inbox) = mpsc::channel(256);
    let config = LinkConfig {
        id: 0,
        server,
        name: "conformance".into(),
        subjects: vec![subject::shown(name, "*"), subject::driver_status(name)],
        tls,
    };
    let link = Link::open(config, clock, sender);
    let wire = Wire::new(move |subject, bytes| link.send(subject, bytes), inbox);
    check_driver(name, wire, signs).await
}

struct Check<'a> {
    name: &'a str,
    wire: Wire,
    agent: u64,
    request: u64,
    broken: Vec<String>,
}

enum Heard {
    Shown(DeviceId, Shown),
    Status(DriverStatus),
}

impl Check<'_> {
    fn broken(&mut self, rule: impl Into<String>) {
        self.broken.push(rule.into());
    }

    async fn run(&mut self, signs: &[TestSign]) {
        // It may have been started at the same moment.
        let mut first = None;
        for _ in 0..5 {
            first = self.status().await;
            if first.is_some() {
                break;
            }
        }
        let Some(first) = first else {
            return self.broken("it sends a status twice a second");
        };
        let mine: BTreeSet<_> = signs.iter().map(|sign| sign.device.as_str()).collect();
        let listed: BTreeSet<_> = first.signs.iter().map(|s| s.device_id.as_str()).collect();
        if !mine.is_subset(&listed) {
            self.broken("its status has every device");
        }

        for sign in signs {
            for value in &sign.values {
                self.show(sign, Some(value)).await;
                self.shows(sign, value).await;
            }
            // Once more the same.
            let [_, value] = &sign.values;
            self.show(sign, Some(value)).await;
            self.shows(sign, value).await;

            // Every sign can show nothing at all, on purpose.
            let blank = OutputValue::blank();
            self.show(sign, Some(&blank)).await;
            self.shows(sign, &blank).await;
            self.show(sign, Some(value)).await;
            self.shows(sign, value).await;

            // Neither of these changes the sign.
            if self.show(sign, None).await {
                self.broken("a request without a value is refused");
            }
            self.shows(sign, value).await;
            let subject = subject::show(self.name, &sign.device);
            (self.wire.send)(subject, vec![0xff; 7]);
            self.shows(sign, value).await;
        }

        // Many at once are carried out in the order in which they were sent. Every sign shows its second
        // value now, so the first one comes last: one that only answers, and carries nothing out, is found.
        let mut asked = Vec::new();
        let mut last = BTreeMap::new();
        for index in [1, 0] {
            for sign in signs {
                let value = &sign.values[index];
                asked.push((sign.device.clone(), self.ask(sign, Some(value))));
                last.insert(sign.device.clone(), (sign, value));
            }
        }
        let mut answered = Vec::new();
        let mut refused = false;
        let each = ANSWER_WITHIN * u32::try_from(asked.len()).unwrap_or(u32::MAX);
        let until = Instant::now() + each;
        while answered.len() < asked.len() {
            match self.hear(until).await {
                Some(Heard::Shown(device, shown)) => {
                    refused |= !shown.refusal.is_empty() || shown.agent != self.agent;
                    answered.push((device, shown.request));
                }
                Some(Heard::Status(_)) => {}
                None => break,
            }
        }
        if answered != asked || refused {
            self.broken("requests are carried out and answered in order");
        }
        for (sign, value) in last.into_values() {
            self.shows(sign, value).await;
        }
    }

    fn ask(&mut self, sign: &TestSign, value: Option<&OutputValue>) -> u64 {
        self.request += 1;
        let show = Show {
            request: self.request,
            agent: self.agent,
            value: value.cloned(),
        };
        let subject = subject::show(self.name, &sign.device);
        self.wire.send(subject, &show);
        self.request
    }

    /// Shows a value and checks the answer. Returns whether it was accepted.
    async fn show(&mut self, sign: &TestSign, value: Option<&OutputValue>) -> bool {
        let request = self.ask(sign, value);
        // Whatever else it says meanwhile.
        let until = Instant::now() + ANSWER_WITHIN;
        loop {
            match self.hear(until).await {
                Some(Heard::Shown(device, shown)) => {
                    if (shown.agent, shown.request) != (self.agent, request)
                        || device != sign.device
                    {
                        self.broken("an answer has the numbers and the device of its request");
                    }
                    if value.is_some() && !shown.refusal.is_empty() {
                        let device = &sign.device;
                        self.broken(format!("{device} can show {value:?}: {}", shown.refusal));
                    }
                    return shown.refusal.is_empty();
                }
                Some(Heard::Status(_)) => {}
                None => {
                    self.broken("it answers within 300 ms");
                    return false;
                }
            }
        }
    }

    /// Checks what the driver says that the sign shows.
    async fn shows(&mut self, sign: &TestSign, value: &OutputValue) {
        let last = (self.agent, self.request);
        // One may have been under way.
        for _ in 0..3 {
            let Some(status) = self.status().await else {
                return self.broken("it sends a status twice a second");
            };
            if (status.agent, status.request) != last {
                continue;
            }
            let mut signs = status.signs.iter();
            let said = signs.find(|said| said.device_id == sign.device.as_str());
            if !said.is_some_and(|said| said.healthy && said.shows.as_ref() == Some(value)) {
                self.broken(format!("{} shows {value:?}: {said:?}", sign.device));
            }
            return;
        }
        self.broken("its status has the number of the last request");
    }

    async fn status(&mut self) -> Option<DriverStatus> {
        let until = Instant::now() + STATUS_WITHIN;
        loop {
            match self.hear(until).await? {
                Heard::Status(status) => return Some(status),
                Heard::Shown(..) => self.broken("it answers each request once"),
            }
        }
    }

    async fn hear(&mut self, until: Instant) -> Option<Heard> {
        loop {
            let received = timeout_at(until, self.wire.inbox.recv()).await;
            let Incoming {
                subject, payload, ..
            } = received.ok()??;
            let heard = if subject == subject::driver_status(self.name) {
                DriverStatus::decode(payload).map(Heard::Status)
            } else if let Some((_, device)) = subject::driver_and_device(&subject) {
                Shown::decode(payload).map(|shown| Heard::Shown(DeviceId::new(device), shown))
            } else {
                continue;
            };
            match heard {
                Ok(heard) => return Some(heard),
                Err(error) => self.broken(format!("its messages can be decoded: {error}")),
            }
        }
    }
}
