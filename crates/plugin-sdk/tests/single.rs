//! Spec 007, AC6 without a bus: one integration at a time, on a model of the lease store.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_host::Clock;
use caudalis_lease::{LeaseId, MemoryStore, Scope, StoreOp, StoreOutcome};
use caudalis_plugin_sdk::{Guard, Integration, SingleActive};
use caudalis_proto::plugin::lease_answer::Outcome;
use caudalis_proto::plugin::lease_request::Operation;
use caudalis_proto::plugin::{
    LeaseAnswer, LeaseFree, LeaseGranted, LeaseHeld, LeaseNotHeld, LeaseRenewed, LeaseRequest,
};
use caudalis_proto::{Now, SiteId, Uptime};

#[derive(Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now(&self) -> Now {
        Now {
            uptime: Uptime::from_millis(self.0.load(Ordering::SeqCst)),
            ..Now::default()
        }
    }
}

#[derive(Clone, Default)]
struct Plugin(Arc<Mutex<Option<Guard>>>);

impl SingleActive for Plugin {
    fn active(&mut self, guard: Guard) {
        assert!(guard.open());
        let before = self.0.lock().unwrap().replace(guard);
        assert!(before.is_none(), "active twice");
    }

    fn standby(&mut self) {
        let guard = self.0.lock().unwrap().take();
        assert!(!guard.expect("it was active").open());
    }
}

/// Does what the node does.
fn answer(
    store: &mut MemoryStore,
    now: Uptime,
    node: usize,
    request: &LeaseRequest,
) -> LeaseAnswer {
    let lease = LeaseId(request.lease);
    let op = match request.operation.clone().unwrap() {
        Operation::Read(_) => StoreOp::Read,
        Operation::Acquire(acquire) => StoreOp::Acquire {
            lease,
            node: format!("n{node}").as_str().into(),
            site: "a".into(),
            ttl: Duration::from_millis(acquire.ttl_ms.into()),
            above: 0,
        },
        Operation::Renew(renew) => StoreOp::Renew {
            lease,
            epoch: renew.epoch,
        },
        Operation::Release(release) => StoreOp::Release {
            lease,
            epoch: release.epoch,
            to: SiteId::new(release.to_site),
        },
    };
    let millis = |time: Duration| time.as_millis() as u32;
    let outcome = match store.apply(now, &Scope("p".into()), &op) {
        StoreOutcome::Free { reserved_for } => Outcome::Free(LeaseFree {
            reserved_for_site: reserved_for.map_or(String::new(), |s| s.as_str().into()),
        }),
        StoreOutcome::Held {
            lease: held, site, ..
        } => Outcome::Held(LeaseHeld {
            by_you: held == lease,
            site_id: site.as_str().into(),
        }),
        StoreOutcome::Granted { epoch, remaining } => Outcome::Granted(LeaseGranted {
            epoch,
            remaining_ms: millis(remaining),
        }),
        StoreOutcome::Renewed { remaining } => Outcome::Renewed(LeaseRenewed {
            remaining_ms: millis(remaining),
        }),
        StoreOutcome::NotHeld => Outcome::NotHeld(LeaseNotHeld {}),
    };
    LeaseAnswer {
        request: request.request,
        instance: request.instance,
        outcome: Some(outcome),
    }
}

struct World {
    clock: Arc<TestClock>,
    store: MemoryStore,
    plugins: Vec<(Integration<Plugin>, Plugin)>,
    /// Frozen or cut off.
    stopped: Option<usize>,
    epochs: Vec<u64>,
}

impl World {
    fn new() -> Self {
        let clock = Arc::new(TestClock::default());
        let plugins = (0..4).map(|n| {
            let plugin = Plugin::default();
            let clock = clock.clone();
            let site = SiteId::new("a");
            let made = Integration::new("p", site, 1_000_000 * (n + 1), clock, plugin.clone());
            (made, plugin)
        });
        Self {
            plugins: plugins.collect(),
            clock,
            store: MemoryStore::default(),
            stopped: None,
            epochs: Vec::new(),
        }
    }

    fn active(&self) -> Vec<usize> {
        let open = |plugin: &Plugin| plugin.0.lock().unwrap().as_ref().is_some_and(Guard::open);
        let plugins = self.plugins.iter().enumerate();
        plugins
            .filter(|(_, (_, p))| open(p))
            .map(|(n, _)| n)
            .collect()
    }

    /// `deaf` lets the one that is stopped run on without answers.
    fn run(&mut self, millis: u64, deaf: bool) {
        for _ in 0..millis / 10 {
            self.clock.0.fetch_add(10, Ordering::SeqCst);
            let now = self.clock.now().uptime;
            for (n, (integration, plugin)) in self.plugins.iter_mut().enumerate() {
                let stopped = self.stopped == Some(n);
                if stopped && !deaf {
                    continue;
                }
                if let Some(request) = integration.on_tick().filter(|_| !stopped) {
                    integration.on_answer(answer(&mut self.store, now, n, &request));
                }
                if let Some(guard) = &*plugin.0.lock().unwrap()
                    && self.epochs.last() != Some(&guard.epoch())
                {
                    self.epochs.push(guard.epoch());
                }
            }
            assert!(self.active().len() <= 1, "{:?}", self.active());
        }
    }
}

#[test]
fn inv_01_02_04_one_integration_at_a_time() {
    for deaf in [true, false] {
        let mut world = World::new();
        world.run(5_000, true);
        for _ in 0..5 {
            let [active] = world.active()[..] else {
                panic!("nobody is active");
            };
            world.stopped = Some(active);
            world.run(1_500, deaf);
            world.run(1_500, deaf);
            let [next] = world.active()[..] else {
                panic!("nobody took over");
            };
            assert_ne!(next, active);
            // Frozen until now, it has not been told. Its guard knows.
            let told = world.plugins[active].1.0.lock().unwrap().is_none();
            assert_eq!(told, deaf);
            world.stopped = None;
            world.run(1_000, true);
            assert!(world.plugins[active].1.0.lock().unwrap().is_none());
        }
        assert_eq!(world.epochs, [1, 2, 3, 4, 5, 6]);
    }
}

#[test]
fn a_release_hands_over_at_once() {
    let mut world = World::new();
    world.run(1_000, true);
    let active = world.active()[0];
    world.plugins[active].0.release("a".into());
    assert!(world.active().is_empty());
    world.run(500, true);
    assert_eq!(world.active().len(), 1);
    assert_eq!(world.epochs, [1, 2]);
}

/// Answers reach every instance of the plugin at a node.
#[test]
fn an_answer_to_another_instance_is_ignored() {
    let clock = Arc::new(TestClock::default());
    let plugin = Plugin::default();
    let mut integration = Integration::new("p", "a".into(), 7, clock, plugin);
    let request = integration.on_tick().unwrap();
    integration.on_answer(LeaseAnswer {
        request: request.request,
        instance: 8,
        outcome: Some(Outcome::Granted(LeaseGranted {
            epoch: 1,
            remaining_ms: 2_000,
        })),
    });
    assert!(!integration.is_active());
}

/// The answer that says it got the lease is lost. The next one says that it holds it, and it
/// need not wait for its own lease to run out.
#[test]
fn a_lost_answer_costs_little() {
    let clock = Arc::new(TestClock::default());
    let mut store = MemoryStore::default();
    let mut integration = Integration::new("p", "a".into(), 7, clock.clone(), Plugin::default());
    let mut lost_at = None;
    while !integration.is_active() {
        let now = Uptime::from_millis(clock.0.fetch_add(10, Ordering::SeqCst) + 10);
        assert!(lost_at.is_none_or(|at| now.since(at) < Duration::from_millis(1_000)));
        let Some(request) = integration.on_tick() else {
            continue;
        };
        let answer = answer(&mut store, now, 0, &request);
        if lost_at.is_none() && matches!(answer.outcome, Some(Outcome::Granted(_))) {
            lost_at = Some(now);
        } else {
            integration.on_answer(answer);
        }
    }
    assert!(lost_at.is_some());
}
