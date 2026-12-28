//! Spec 007, AC8: the conformance check finds each rule that a driver breaks.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_host::{Incoming, subject};
use caudalis_plugin_sdk::{Driver, Refused, Sign, TestSign, Wire, check_driver, serve_driver};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::plugin::{Show, Shown};
use caudalis_proto::sign::{DriverSigns, SignLink};
use caudalis_proto::{DeviceId, Message};
use tokio::sync::mpsc;

/// What a driver does wrong.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Flaw {
    None,
    RefusesAll,
    ForgetsASign,
    ReportsTheOldValue,
    ShowsNothing,
    Slow,
    /// Slow, and talkative meanwhile.
    SlowWithStatus,
    /// It takes a low number for an old request, also after the agent has restarted.
    DropsLowNumbers,
    /// It never says that a sign works.
    Ill,
    Silent,
    // On the wire.
    LosesTheNumber,
    AnswersTwice,
    OutOfOrder,
    DiesOfGarbage,
}

struct TestDriver {
    flaw: Flaw,
    signs: BTreeMap<DeviceId, Option<OutputValue>>,
}

impl Driver for TestDriver {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), Refused> {
        if self.flaw == Flaw::RefusesAll {
            return Err(Refused(String::new()));
        }
        let shows = self.signs.get_mut(device).ok_or(Refused("no".into()))?;
        if self.flaw != Flaw::ReportsTheOldValue {
            *shows = Some(value.clone());
        }
        Ok(())
    }

    fn signs(&mut self) -> Vec<Sign> {
        let signs = self.signs.iter().map(|(device, shows)| Sign {
            device: device.clone(),
            shows: shows.clone(),
            healthy: self.flaw != Flaw::Ill,
        });
        let skipped = usize::from(self.flaw == Flaw::ForgetsASign);
        signs.skip(skipped).collect()
    }

    fn links(&mut self) -> Vec<SignLink> {
        let links = self.signs.keys().map(|device| SignLink {
            device_id: device.as_str().to_owned(),
            protocol: "test".to_owned(),
            answers: true,
            ..SignLink::default()
        });
        links.collect()
    }
}

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

type Sender = mpsc::Sender<Incoming>;

fn deliver(to: &Sender, subject: String, payload: Vec<u8>) {
    let _ = to.try_send(Incoming {
        link: 0,
        subject,
        payload: payload.into(),
    });
}

async fn check(flaw: Flaw) -> Vec<String> {
    let (to_driver, driver_inbox) = mpsc::channel(100);
    let (to_check, check_inbox) = mpsc::channel(100);
    let chat = to_check.clone();
    let from_driver = move |subject: String, mut bytes: Vec<u8>| {
        let answer = subject.ends_with(".shown");
        match flaw {
            Flaw::Silent if answer => return,
            Flaw::LosesTheNumber if answer => {
                let mut shown = Shown::decode(&*bytes).unwrap();
                shown.request = 0;
                bytes = shown.encode_to_vec();
            }
            Flaw::AnswersTwice if answer => deliver(&to_check, subject.clone(), bytes.clone()),
            _ => {}
        }
        deliver(&to_check, subject, bytes);
    };
    let highest = Mutex::new(0);
    let waiting = Arc::new(Mutex::new(Vec::new()));
    let dead = AtomicBool::new(false);
    let sent = waiting.clone();
    let to_check_from = move |subject: String, mut bytes: Vec<u8>| {
        match Show::decode(&*bytes) {
            Err(_) if flaw == Flaw::DiesOfGarbage => dead.store(true, Ordering::Relaxed),
            Ok(mut show) if flaw == Flaw::ShowsNothing && show.value.is_none() => {
                show.value = Some(speed(30));
                bytes = show.encode_to_vec();
            }
            Ok(show) if flaw == Flaw::DropsLowNumbers => {
                let mut highest = highest.lock().unwrap();
                if show.request <= *highest {
                    return;
                }
                *highest = show.request;
            }
            _ => {}
        }
        if !dead.load(Ordering::Relaxed) {
            sent.lock().unwrap().push((subject, bytes));
        }
    };
    let pass_on = async {
        loop {
            let slow = matches!(flaw, Flaw::Slow | Flaw::SlowWithStatus);
            tokio::time::sleep(Duration::from_millis(if slow { 400 } else { 5 })).await;
            let mut messages = std::mem::take(&mut *waiting.lock().unwrap());
            if flaw == Flaw::OutOfOrder {
                messages.reverse();
            }
            for (subject, bytes) in messages {
                deliver(&to_driver, subject, bytes);
            }
        }
    };
    let ids = ["s1", "s2"].map(DeviceId::new);
    let driver = TestDriver {
        flaw,
        signs: ids.iter().map(|id| (id.clone(), None)).collect(),
    };
    let signs = ids.map(|device| TestSign {
        device,
        values: [speed(50), speed(80)],
    });
    let served = serve_driver("d", Wire::new(from_driver, driver_inbox), driver);
    let checked = check_driver("d", Wire::new(to_check_from, check_inbox), &signs);
    let chatter = async {
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if flaw == Flaw::SlowWithStatus {
                deliver(&chat, subject::driver_status("d"), Vec::new());
            }
        }
    };
    tokio::select! {
        () = chatter => Vec::new(),
        () = served => vec!["the driver stopped".into()],
        () = pass_on => Vec::new(),
        broken = checked => broken,
    }
}

/// Spec 046, AC5.
#[tokio::test(start_paused = true)]
async fn a_driver_tells_what_its_signs_are() {
    let (_to_driver, inbox) = mpsc::channel(100);
    let (told, mut heard) = mpsc::channel(100);
    let driver = TestDriver {
        flaw: Flaw::None,
        signs: [(DeviceId::new("s1"), None)].into(),
    };
    let served = serve_driver(
        "d",
        Wire::new(move |to, bytes| deliver(&told, to, bytes), inbox),
        driver,
    );
    let listens = async {
        loop {
            let message = heard.recv().await.unwrap();
            if message.subject == subject::driver_signs("d") {
                break DriverSigns::decode(&*message.payload).unwrap();
            }
        }
    };
    let signs = tokio::select! {
        () = served => panic!("the driver stopped"),
        signs = tokio::time::timeout(Duration::from_secs(11), listens) => signs.unwrap(),
    };
    let ids: Vec<_> = signs
        .signs
        .iter()
        .map(|link| link.device_id.as_str())
        .collect();
    assert_eq!(ids, ["s1"]);
}

#[tokio::test(start_paused = true)]
async fn a_good_driver_passes() {
    assert_eq!(check(Flaw::None).await, Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn each_broken_rule_is_found() {
    for (flaw, rule) in [
        (Flaw::RefusesAll, "s1 can show"),
        (Flaw::ForgetsASign, "its status has every device"),
        (Flaw::ReportsTheOldValue, "s1 shows"),
        (Flaw::Slow, "it answers within 300 ms"),
        (Flaw::SlowWithStatus, "it answers within 300 ms"),
        (Flaw::DropsLowNumbers, "it answers within 300 ms"),
        (Flaw::Ill, "s1 shows"),
        (Flaw::Silent, "it answers within 300 ms"),
        (Flaw::LosesTheNumber, "an answer has the numbers"),
        (Flaw::AnswersTwice, "it answers each request once"),
        (Flaw::ShowsNothing, "a request without a value is refused"),
        (
            Flaw::OutOfOrder,
            "requests are carried out and answered in order",
        ),
        (Flaw::DiesOfGarbage, "it answers within 300 ms"),
    ] {
        let broken = check(flaw).await;
        assert!(
            broken.iter().any(|b| b.starts_with(rule)),
            "{flaw:?}: {broken:?}"
        );
    }
}
