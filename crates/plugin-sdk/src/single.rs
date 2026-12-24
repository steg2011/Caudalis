use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use caudalis_host::{BadServer, Clock, Link, LinkConfig, Tls, check_server, random, subject};
use caudalis_lease::{
    LeaseConfig, LeaseId, LeaseManager, Scope, StoreOp, StoreOutcome, StoreReply,
};
use caudalis_proto::plugin::lease_answer::Outcome;
use caudalis_proto::plugin::lease_request::Operation;
use caudalis_proto::plugin::{
    LeaseAcquire, LeaseAnswer, LeaseRead, LeaseRelease, LeaseRenew, LeaseRequest,
};
use caudalis_proto::{Message, NodeId, SiteId, Uptime};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tracing::{debug, info};

use crate::Wire;

const TICK: Duration = Duration::from_millis(20);
/// The node gives up on a member of the lease store after 250 ms and asks another the next
/// time.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(300);
const CAPACITY: usize = 256;
const LEAVES_WITHIN: Duration = Duration::from_millis(200);

/// An integration of which only one may act at a time: a session with a fixed name, a master
/// on a bus with one master.
///
/// It runs at every node. The callbacks must return quickly: while one runs, the lease is
/// not renewed.
pub trait SingleActive {
    /// This one is to act from now on. Ask the guard immediately before each thing that no
    /// other may be doing at the same time.
    fn active(&mut self, guard: Guard);

    /// Stop. Another one may be active already.
    fn standby(&mut self);
}

/// Says whether this instance may still act. The process may be frozen at any point and run
/// on after another instance has taken over, so what was true at the callback may not be now.
#[derive(Clone)]
pub struct Guard {
    epoch: u64,
    /// In milliseconds of uptime. Moved on by each renewal.
    fence: Arc<AtomicU64>,
    clock: Arc<dyn Clock>,
}

impl Guard {
    /// Whether it may act at this moment. The answer must not be kept.
    pub fn open(&self) -> bool {
        let fence = Uptime::from_millis(self.fence.load(Ordering::SeqCst));
        self.clock.now().uptime < fence
    }

    /// Rises with each tenure. An external system that can compare it should be told, and
    /// should refuse whoever comes with a lower one.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

/// Where an integration runs.
#[derive(Clone, Debug)]
pub struct IntegrationConfig {
    /// Its name in the configuration of the nodes.
    pub name: String,
    /// The site of the node it runs at.
    pub site: SiteId,
    /// The bus server of that node, as `host:port`.
    pub server: String,
    /// How to prove that this is the integration. `None` only in a lab.
    pub tls: Option<Tls>,
}

/// Decides whether an integration is active. It does no I/O.
pub struct Integration<P> {
    plugin: P,
    manager: LeaseManager,
    clock: Arc<dyn Clock>,
    instance: u64,
    /// The fence that the guard of the present tenure looks at.
    active: Option<(u64, Arc<AtomicU64>)>,
    /// The tenure that the last request was about.
    asked: LeaseId,
}

impl<P: SingleActive> Integration<P> {
    /// Starts on standby. `instance` must be random.
    pub fn new(name: &str, site: SiteId, instance: u64, clock: Arc<dyn Clock>, plugin: P) -> Self {
        // The node fills in who asks.
        let mut config = LeaseConfig::new(Scope(name.into()), NodeId::new("self"), site, 1);
        config.request_timeout = REQUEST_TIMEOUT;
        let first = (instance >> 2) + 1;
        let manager = LeaseManager::new(config, first, clock.now().uptime);
        Self {
            plugin,
            clock,
            instance,
            active: None,
            asked: manager.lease_id(),
            manager,
        }
    }

    /// The plugin.
    pub fn plugin(&mut self) -> &mut P {
        &mut self.plugin
    }

    /// Does what is due. Call it often, and send the request that it returns.
    pub fn on_tick(&mut self) -> Option<LeaseRequest> {
        self.settle();
        let request = self.manager.poll(self.clock.now().uptime, true)?;
        self.asked = self.manager.lease_id();
        let operation = match request.op {
            StoreOp::Read => Operation::Read(LeaseRead {}),
            StoreOp::Acquire { ttl, .. } => Operation::Acquire(LeaseAcquire {
                ttl_ms: ttl.as_millis() as u32,
            }),
            StoreOp::Renew { epoch, .. } => Operation::Renew(LeaseRenew { epoch }),
            StoreOp::Release { epoch, to, .. } => Operation::Release(LeaseRelease {
                epoch,
                to_site: to.as_str().to_owned(),
            }),
        };
        Some(LeaseRequest {
            request: request.id,
            instance: self.instance,
            lease: self.asked.0,
            operation: Some(operation),
        })
    }

    /// Takes the node's answer.
    pub fn on_answer(&mut self, answer: LeaseAnswer) {
        // Answers to every instance of this plugin at this node come here.
        if answer.instance != self.instance {
            return;
        }
        let millis = |ms| Duration::from_millis(u64::from(ms));
        let outcome = match answer.outcome {
            Some(Outcome::Free(free)) => StoreOutcome::Free {
                reserved_for: Some(free.reserved_for_site)
                    .filter(|site| !site.is_empty())
                    .map(SiteId::new),
            },
            Some(Outcome::Held(held)) => StoreOutcome::Held {
                // Any but its own will do.
                lease: if held.by_you { self.asked } else { LeaseId(0) },
                site: SiteId::new(held.site_id),
                // The contract does not say.
                epoch: 0,
            },
            Some(Outcome::Granted(granted)) => StoreOutcome::Granted {
                epoch: granted.epoch,
                remaining: millis(granted.remaining_ms),
            },
            Some(Outcome::Renewed(renewed)) => StoreOutcome::Renewed {
                remaining: millis(renewed.remaining_ms),
            },
            Some(Outcome::NotHeld(_)) => StoreOutcome::NotHeld,
            None => return debug!("an answer that this release does not know"),
        };
        let reply = StoreReply {
            id: answer.request,
            outcome,
        };
        self.manager.on_reply(self.clock.now().uptime, &reply);
        self.settle();
    }

    /// Stops acting and leaves the lease to a site, which may be its own.
    pub fn release(&mut self, to: SiteId) {
        self.manager.release(self.clock.now().uptime, to);
        self.settle();
    }

    /// Whether this one is active.
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Tells the plugin of any change, and the guard of the new fence.
    fn settle(&mut self) {
        let now = self.clock.now().uptime;
        let epoch = self.manager.authority(now);
        let fence = self.manager.fence_at().unwrap_or_default().as_millis();
        if let Some((held, guard)) = &self.active {
            if epoch == Some(*held) {
                guard.store(fence, Ordering::SeqCst);
                return;
            }
            guard.store(0, Ordering::SeqCst);
            info!(epoch = held, "on standby");
            self.active = None;
            self.plugin.standby();
        }
        if let Some(epoch) = epoch {
            let fence = Arc::new(AtomicU64::new(fence));
            self.active = Some((epoch, fence.clone()));
            info!(epoch, "active");
            let clock = self.clock.clone();
            self.plugin.active(Guard {
                epoch,
                fence,
                clock,
            });
        }
    }
}

/// Runs an integration beside its node, until `stop` is over. Then it goes to standby and
/// gives the lease back, so that another instance need not wait for it to run out.
pub async fn run_integration(
    config: IntegrationConfig,
    clock: Arc<dyn Clock>,
    plugin: impl SingleActive,
    stop: impl Future<Output = ()>,
) -> Result<(), BadServer> {
    check_server(&config.server)?;
    let (sender, inbox) = mpsc::channel(CAPACITY);
    let link = LinkConfig {
        id: 0,
        server: config.server,
        name: format!("plugin {}", config.name),
        subjects: vec![subject::plugin_answer(&config.name)],
        tls: config.tls,
    };
    let link = Link::open(link, clock.clone(), sender);
    let mut wire = Wire::new(move |subject, bytes| link.send(subject, bytes), inbox);
    let site = config.site.clone();
    let mut integration = Integration::new(&config.name, config.site, random(), clock, plugin);
    let mut stop = pin!(stop);
    let mut stopping = false;
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = &mut stop, if !stopping => {
                stopping = true;
                if !integration.is_active() {
                    return Ok(());
                }
                integration.release(site.clone());
            }
            _ = tick.tick() => {
                let request = integration.on_tick();
                if let Some(request) = &request {
                    wire.send(subject::plugin_lease(&config.name), request);
                }
                let operation = request.and_then(|request| request.operation);
                if matches!(operation, Some(Operation::Release(_))) {
                    // It needs a moment to leave. If it is lost, the lease runs out.
                    tokio::time::sleep(LEAVES_WITHIN).await;
                    return Ok(());
                }
            }
            message = wire.inbox.recv() => match message.map(|m| LeaseAnswer::decode(m.payload)) {
                Some(Ok(answer)) => integration.on_answer(answer),
                Some(Err(error)) => debug!(%error, "undecodable message"),
                None => return Ok(()),
            },
        }
    }
}
