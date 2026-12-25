//! Spec 007, AC6: an integration at every node, of which one is active, on real links.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_host::{Incoming, Link, LinkConfig, subject};
use caudalis_integration::{Lab, NODES, PLUGIN, WITNESS};
use caudalis_plugin_sdk::{Guard, IntegrationConfig, SingleActive, run_integration};
use caudalis_proto::Message;
use caudalis_proto::plugin::lease_request::Operation;
use caudalis_proto::plugin::{LeaseAcquire, LeaseAnswer, LeaseRead, LeaseRequest};
use tokio::sync::Notify;

/// The guards of the instances that are active.
type Active = Arc<Mutex<BTreeMap<&'static str, Guard>>>;

struct Plugin {
    node: &'static str,
    active: Active,
}

impl SingleActive for Plugin {
    fn active(&mut self, guard: Guard) {
        self.active.lock().unwrap().insert(self.node, guard);
    }

    fn standby(&mut self) {
        self.active.lock().unwrap().remove(self.node);
    }
}

fn open(active: &Active) -> Vec<(&'static str, u64)> {
    let active = active.lock().unwrap();
    let open = active.iter().filter(|(_, guard)| guard.open());
    open.map(|(node, guard)| (*node, guard.epoch())).collect()
}

#[test]
fn inv_01_04_one_integration_is_active() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    lab.start_nodes();
    let active = Active::default();
    let stops = NODES.map(|node| (node, Arc::new(Notify::new())));
    let stops = BTreeMap::from(stops);
    for node in NODES {
        let config = IntegrationConfig {
            name: PLUGIN.into(),
            site: node[..1].into(),
            server: lab.bus_seen_from(node, node),
            tls: Some(lab.pki.of(&format!("plugin-{PLUGIN}"))),
        };
        let active = active.clone();
        let plugin = Plugin { node, active };
        let clock = lab.record.clock.clone();
        let stop = stops[node].clone();
        lab.runtime
            .spawn(async move { run_integration(config, clock, plugin, stop.notified()).await });
    }
    let watched = active.clone();
    let watch = lab.runtime.spawn(async move {
        loop {
            let open = open(&watched);
            assert!(open.len() <= 1, "{open:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let limit = Duration::from_secs(10);
    lab.wait_until("one is active", limit, || !open(&active).is_empty());
    let [(first, epoch)] = open(&active)[..] else {
        panic!("not one");
    };
    // It keeps the lease for longer than that lasts.
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(open(&active), [(first, epoch)]);

    lab.lead_etcd_from(first);
    lab.power_off(first);
    let taken = || open(&active).iter().any(|(node, _)| *node != first);
    lab.wait_until("another takes over", Duration::from_secs(5), taken);
    let [(second, next)] = open(&active)[..] else {
        panic!("not one");
    };
    assert_ne!(second, first);
    assert_eq!(next, epoch + 1);
    lab.mend();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(open(&active), [(second, next)]);

    // One that is stopped in good order leaves the lease to others at once.
    stops[second].notify_one();
    let taken = || open(&active).iter().any(|(node, _)| *node != second);
    lab.wait_until(
        "the lease was given back",
        Duration::from_millis(1_500),
        taken,
    );
    assert_eq!(open(&active)[0].1, next + 1);

    // The lease store has forgotten the epoch. A system outside that compares epochs must still take
    // the next one for the newest.
    let [(third, last)] = open(&active)[..] else {
        panic!("not one");
    };
    // The others read the store every 150 ms. What none of them has read yet, only the holder knows.
    std::thread::sleep(Duration::from_secs(1));
    lab.runtime.block_on(async {
        let mut etcd = lab.etcd_client(WITNESS).await;
        let epoch = format!("caudalis/lease/plugin-{PLUGIN}/last");
        assert_eq!(etcd.delete(epoch, None).await.unwrap().deleted(), 1);
    });
    stops[third].notify_one();
    let taken = || open(&active).iter().any(|(node, _)| *node != third);
    lab.wait_until("the next is active", Duration::from_secs(5), taken);
    assert_eq!(open(&active)[0].1, last + 1);

    // AC13: one that asks for more than is good for the lease store gets no answer.
    let (sender, mut inbox) = tokio::sync::mpsc::channel::<Incoming>(1_000);
    let link = LinkConfig {
        id: 0,
        server: lab.bus_seen_from(second, second),
        name: "greedy".into(),
        subjects: vec![subject::plugin_answer(PLUGIN)],
        tls: Some(lab.pki.of(&format!("plugin-{PLUGIN}"))),
    };
    let answers = lab.runtime.block_on(async {
        let link = Link::open(link, lab.record.clock.clone(), sender);
        let request = |request, operation| LeaseRequest {
            request,
            instance: 7,
            lease: 7,
            operation: Some(operation),
        };
        let ask = |ask: LeaseRequest| link.send(subject::plugin_lease(PLUGIN), ask.encode_to_vec());
        let mut answers = Vec::new();
        for number in 0..100 {
            let write = Operation::Acquire(LeaseAcquire { ttl_ms: 2_000 });
            ask(request(2 * number, write));
            ask(request(2 * number + 1, Operation::Read(LeaseRead {})));
            tokio::time::sleep(Duration::from_millis(20)).await;
            while let Ok(message) = inbox.try_recv() {
                let answer = LeaseAnswer::decode(message.payload).unwrap();
                answers.extend((answer.instance == 7).then_some(answer.request));
            }
        }
        answers
    });
    let writes = answers.iter().filter(|request| **request % 2 == 0).count();
    let reads = answers.len() - writes;
    assert!((5..=15).contains(&writes), "{writes} writes");
    assert!(reads > 40, "{reads} reads");
    assert!(!watch.is_finished());
}
