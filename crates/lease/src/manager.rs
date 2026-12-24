use std::time::Duration;

use caudalis_proto::{NodeId, SiteId, Uptime};
use tracing::{debug, info, warn};

use crate::{LeaseId, Scope, StoreOp, StoreOutcome, StoreReply, StoreRequest};

/// Settings of one node's lease manager.
#[derive(Clone, Debug)]
pub struct LeaseConfig {
    /// What the lease covers.
    pub scope: Scope,
    /// This node.
    pub node: NodeId,
    /// The site it is at.
    pub site: SiteId,
    /// How many store endpoints the node can ask, nearest first.
    pub endpoints: usize,
    /// How long the lease lasts without a renewal.
    pub ttl: Duration,
    /// How long after sending one renewal to send the next.
    pub renew_every: Duration,
    /// How long to wait for a reply before asking another endpoint.
    pub request_timeout: Duration,
    /// How long before the lease can run out the holder stops commanding. It must exceed
    /// the most that two clocks can drift apart over one TTL.
    pub fence_margin: Duration,
    /// How often a standby reads the lease.
    pub read_every: Duration,
    /// How much longer a node away from the last holder's site waits before it takes a
    /// free lease.
    pub remote_delay: Duration,
}

impl LeaseConfig {
    /// The default timings.
    pub fn new(scope: Scope, node: NodeId, site: SiteId, endpoints: usize) -> Self {
        Self {
            scope,
            node,
            site,
            endpoints,
            ttl: Duration::from_millis(2_000),
            renew_every: Duration::from_millis(400),
            request_timeout: Duration::from_millis(250),
            fence_margin: Duration::from_millis(300),
            read_every: Duration::from_millis(150),
            remote_delay: Duration::from_millis(300),
        }
    }
}

/// A change in who holds the lease, as this node sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseEvent {
    /// This node now holds the lease.
    Acquired {
        /// The epoch to command under.
        epoch: u64,
    },
    /// This node held the lease and no longer does.
    Lost,
}

#[derive(Clone, Debug)]
enum Role {
    Standby {
        /// When this node first saw the lease free, if it is.
        free_since: Option<Uptime>,
    },
    Holder {
        epoch: u64,
        /// From this moment the node may not command, unless a renewal moves it.
        fence_at: Uptime,
    },
}

#[derive(Clone, Debug)]
struct InFlight {
    id: u64,
    sent_at: Uptime,
    /// It asked for the lease.
    acquires: bool,
}

/// Acquires, renews and fences the control lease for one node.
///
/// It takes only [`Uptime`], so setting the machine's clock cannot move the fence.
///
/// It does no I/O. Call [`poll`](Self::poll) often and pass on the request it returns; give
/// the answer to [`on_reply`](Self::on_reply). Before every command, ask
/// [`authority`](Self::authority).
#[derive(Clone, Debug)]
pub struct LeaseManager {
    config: LeaseConfig,
    /// This node's present or next tenure.
    lease: LeaseId,
    role: Role,
    last_site: Option<SiteId>,
    endpoint: usize,
    next_id: u64,
    next_send: Uptime,
    in_flight: Option<InFlight>,
}

impl LeaseManager {
    /// Starts as a standby. `boot` must be random, and new each time the process starts, so
    /// that a restarted node cannot mistake its earlier tenure for its own.
    pub fn new(config: LeaseConfig, boot: u64, now: Uptime) -> Self {
        Self {
            config,
            lease: LeaseId(boot),
            role: Role::Standby { free_since: None },
            last_site: None,
            endpoint: 0,
            next_id: boot,
            next_send: now,
            in_flight: None,
        }
    }

    /// The epoch this node may command under at this moment, if any (INV-01, INV-02).
    ///
    /// Read the clock immediately before the call and send immediately after it. The answer
    /// must not be kept.
    pub fn authority(&self, now: Uptime) -> Option<u64> {
        match self.role {
            Role::Holder { epoch, fence_at } if now < fence_at => Some(epoch),
            _ => None,
        }
    }

    /// When this node's authority ends unless it is renewed.
    pub fn fence_at(&self) -> Option<Uptime> {
        match self.role {
            Role::Holder { fence_at, .. } => Some(fence_at),
            Role::Standby { .. } => None,
        }
    }

    /// The next request for the store, if one is due.
    pub fn poll(&mut self, now: Uptime) -> Option<StoreRequest> {
        if let Some(in_flight) = &self.in_flight {
            if now.since(in_flight.sent_at) < self.config.request_timeout {
                return None;
            }
            debug!(node = %self.config.node, endpoint = self.endpoint, "lease store did not answer");
            self.endpoint = (self.endpoint + 1) % self.config.endpoints.max(1);
            self.in_flight = None;
            self.next_send = now;
        }
        if now < self.next_send {
            return None;
        }
        let op = match &self.role {
            Role::Holder { epoch, .. } => StoreOp::Renew {
                lease: self.lease,
                epoch: *epoch,
            },
            Role::Standby {
                free_since: Some(since),
            } if now >= *since + self.patience() => StoreOp::Acquire {
                lease: self.lease,
                node: self.config.node.clone(),
                site: self.config.site.clone(),
                ttl: self.config.ttl,
            },
            Role::Standby { .. } => StoreOp::Read,
        };
        self.next_id = self.next_id.wrapping_add(1);
        self.in_flight = Some(InFlight {
            id: self.next_id,
            sent_at: now,
            acquires: matches!(op, StoreOp::Acquire { .. }),
        });
        Some(StoreRequest {
            id: self.next_id,
            endpoint: self.endpoint,
            scope: self.config.scope.clone(),
            op,
        })
    }

    /// Takes the store's answer. A reply to a request that has timed out is ignored; the
    /// next request finds out the same thing.
    pub fn on_reply(&mut self, now: Uptime, reply: &StoreReply) -> Option<LeaseEvent> {
        let (sent_at, acquires) = match &self.in_flight {
            Some(in_flight)
                if in_flight.id == reply.id
                    && now.since(in_flight.sent_at) < self.config.request_timeout =>
            {
                (in_flight.sent_at, in_flight.acquires)
            }
            // After a pause this can be news of a tenure that is long over.
            _ => return None,
        };
        self.in_flight = None;
        match &reply.outcome {
            StoreOutcome::Granted { epoch, remaining } => {
                info!(node = %self.config.node, epoch, "lease acquired");
                self.last_site = Some(self.config.site.clone());
                self.hold(*epoch, sent_at, *remaining);
                Some(LeaseEvent::Acquired { epoch: *epoch })
            }
            StoreOutcome::Renewed { remaining } => {
                if let Role::Holder { epoch, .. } = self.role {
                    self.hold(epoch, sent_at, *remaining);
                }
                None
            }
            StoreOutcome::Held { lease, .. } if *lease == self.lease => {
                // An acquire succeeded but its reply never arrived. Ask again to learn the
                // epoch and the time left.
                self.role = Role::Standby {
                    free_since: Some(Uptime::default()),
                };
                self.next_send = now;
                None
            }
            StoreOutcome::Held { site, .. } => {
                self.last_site = Some(site.clone());
                if acquires {
                    // etcd may have started a lease under this ID before it found the key
                    // taken. That lease is already running out, so it must not be used.
                    self.new_lease_id();
                }
                self.stand_by(None, now + self.config.read_every)
            }
            StoreOutcome::Free => {
                let since = match self.role {
                    Role::Standby {
                        free_since: Some(since),
                    } => since,
                    _ => now,
                };
                let next = (since + self.patience()).max(now);
                self.stand_by(Some(since), next.min(now + self.config.read_every))
            }
            StoreOutcome::NotHeld => self.stand_by(None, now),
        }
    }

    /// How long this node leaves a free lease to nodes nearer the last holder.
    fn patience(&self) -> Duration {
        match &self.last_site {
            Some(site) if *site != self.config.site => self.config.remote_delay,
            _ => Duration::ZERO,
        }
    }

    fn hold(&mut self, epoch: u64, sent_at: Uptime, remaining: Duration) {
        // The store counted `remaining` from some moment after `sent_at`, so counting from
        // `sent_at` can only end sooner.
        let fence_at = sent_at + remaining.saturating_sub(self.config.fence_margin);
        self.role = Role::Holder { epoch, fence_at };
        self.next_send = sent_at + self.config.renew_every.min(remaining / 4);
    }

    fn stand_by(&mut self, free_since: Option<Uptime>, next_send: Uptime) -> Option<LeaseEvent> {
        let held = matches!(self.role, Role::Holder { .. });
        self.role = Role::Standby { free_since };
        self.next_send = next_send;
        if held {
            warn!(node = %self.config.node, "lease lost");
            // That tenure is over for good. The next one needs its own ID.
            self.new_lease_id();
        }
        held.then_some(LeaseEvent::Lost)
    }

    fn new_lease_id(&mut self) {
        self.lease = LeaseId(self.lease.0.wrapping_add(1));
    }
}
