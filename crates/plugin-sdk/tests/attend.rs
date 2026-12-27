//! Spec 042, AC7: a driver leaves alone what its field processor has no right to.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_host::{Incoming, SystemClock, subject};
use caudalis_plugin_sdk::{Controller, Controllers, Driver, Refused, Sign, Wire, serve_driver};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::plugin::Attend;
use caudalis_proto::{DeviceId, Message, Uptime};
use tokio::sync::mpsc;

type Log = Arc<Mutex<Vec<BTreeSet<DeviceId>>>>;

fn ids(devices: &[&str]) -> BTreeSet<DeviceId> {
    devices.iter().map(DeviceId::new).collect()
}

struct Told(Log);

impl Driver for Told {
    fn show(&mut self, _: &DeviceId, _: &OutputValue) -> Result<(), Refused> {
        Ok(())
    }

    fn signs(&mut self) -> Vec<Sign> {
        Vec::new()
    }

    fn attend(&mut self, devices: &BTreeSet<DeviceId>) {
        self.0.lock().unwrap().push(devices.clone());
    }
}

/// Serves for a minute, while a field processor says these things at these seconds.
async fn told(said: &[(u64, &[&str])]) -> Vec<BTreeSet<DeviceId>> {
    let log = Log::default();
    let (to, inbox) = mpsc::channel(100);
    let served = serve_driver("d", Wire::new(|_, _| {}, inbox), Told(log.clone()));
    let speaking = async {
        for second in 0..60 {
            for (_, devices) in said.iter().filter(|(at, _)| *at == second) {
                let attend = Attend {
                    agent: 1,
                    device_ids: devices.iter().map(|id| (*id).to_owned()).collect(),
                };
                let message = Incoming {
                    link: 0,
                    subject: subject::attend("d"),
                    payload: attend.encode_to_vec().into(),
                };
                to.send(message).await.unwrap();
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    tokio::select! {
        () = served => {}
        () = speaking => {}
    }
    let log = log.lock().unwrap();
    log.clone()
}

#[tokio::test(start_paused = true)]
async fn inv_08_a_driver_is_told_what_its_field_processor_looks_after() {
    // One of the release before says nothing, and looks after all.
    assert_eq!(told(&[]).await, []);
    let all: &[&str] = &["s1", "s2"];
    let steady: Vec<_> = (0..60).map(|second| (second, all)).collect();
    assert_eq!(told(&steady).await, [ids(all)]);
    let mut moves = steady.clone();
    moves[30..].fill((0, &["s2"]));
    (30..60).for_each(|second| moves[second].0 = second as u64);
    assert_eq!(told(&moves).await, [ids(all), ids(&["s2"])]);
}

#[tokio::test(start_paused = true)]
async fn inv_16_a_driver_leaves_everything_when_its_field_processor_is_silent() {
    let steady: Vec<(u64, &[&str])> = (0..20).map(|second| (second, &["s1"][..])).collect();
    assert_eq!(told(&steady).await, [ids(&["s1"]), ids(&[])]);
}

#[derive(Default)]
struct Line {
    calls: BTreeMap<&'static str, u32>,
}

struct TestController {
    signs: Vec<DeviceId>,
    line: Arc<Mutex<Line>>,
}

impl TestController {
    fn count(&self, call: &'static str) {
        *self.line.lock().unwrap().calls.entry(call).or_default() += 1;
    }
}

impl Controller for TestController {
    fn show(&mut self, _: &DeviceId, _: &OutputValue, _: Uptime) -> Result<(), Refused> {
        self.count("show");
        Ok(())
    }

    fn poll(&mut self, _: Uptime) -> Result<(), Refused> {
        self.count("poll");
        Ok(())
    }

    fn prepare(&mut self, _: Uptime) -> bool {
        false
    }

    fn signs(&self) -> Vec<Sign> {
        let sign = |device: &DeviceId| Sign {
            device: device.clone(),
            shows: None,
            healthy: true,
        };
        self.signs.iter().map(sign).collect()
    }

    fn leave(&mut self) {
        self.count("leave");
    }
}

#[test]
fn inv_08_a_controller_is_left_alone_until_somebody_looks_after_a_sign_of_it() {
    let lines: [Arc<Mutex<Line>>; 2] = Default::default();
    let controller = |signs: &[&str], line: &Arc<Mutex<Line>>| TestController {
        signs: signs.iter().map(DeviceId::new).collect(),
        line: line.clone(),
    };
    let both = vec![
        controller(&["s1", "s2"], &lines[0]),
        controller(&["s3"], &lines[1]),
    ];
    let mut driver = Controllers::start(both, Arc::new(SystemClock::new().unwrap())).unwrap();
    driver.attend(&ids(&["s2"]));
    let value: OutputValue = Value::SpeedKmh(60).into();
    assert!(
        driver.show(&"s1".into(), &value).is_ok(),
        "it shares a controller with s2"
    );
    let refused = driver.show(&"s3".into(), &value).unwrap_err();
    assert!(refused.0.contains("does not look after"), "{refused:?}");
    let calls = |line: usize, call| lines[line].lock().unwrap().calls.get(call).copied();
    // It was left once, and has not been spoken to.
    assert_eq!(
        [calls(1, "leave"), calls(1, "show"), calls(1, "poll")],
        [Some(1), None, None]
    );
    assert_eq!(calls(0, "leave"), None);
    driver.attend(&ids(&["s3"]));
    assert!(driver.show(&"s3".into(), &value).is_ok());
    assert!(driver.show(&"s1".into(), &value).is_err());
    assert_eq!(calls(0, "leave"), Some(1));
}
