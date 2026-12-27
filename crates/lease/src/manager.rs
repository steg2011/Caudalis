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
    /// How long a node leaves a lease alone that was released to another site.
    pub reserved_delay: Duration,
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
            reserved_delay: Duration::from_millis(1_000),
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
    /// This node has stopped commanding and is telling the store so.
    Releasing { epoch: u64, to: SiteId },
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
    /// The site the lease was released to, if it is free for that reason.
    reserved_for: Option<SiteId>,
    endpoint: usize,
    next_id: u64,
    next_send: Uptime,
    in_flight: Option<InFlight>,
    /// The highest epoch that this node knows of.
    seen: u64,
    /// The epoch of a tenure under this node's lease ID that the store has and this node was
    /// never told of, because the reply to its acquire was lost. 0 if the store did not say.
    unheard: Option<u64>,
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
            reserved_for: None,
            endpoint: 0,
            next_id: boot,
            next_send: now,
            in_flight: None,
            seen: 0,
            unheard: None,
        }
    }

    /// There has been this epoch. No later tenure of this node has one that is not higher, even if
    /// the store has forgotten it (INV-04).
    pub fn has_seen(&mut self, epoch: u64) {
        self.seen = self.seen.max(epoch);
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

    /// The present or the next tenure.
    pub fn lease_id(&self) -> LeaseId {
        self.lease
    }

    /// The site this node is at.
    pub fn site(&self) -> &SiteId {
        &self.config.site
    }

    /// The site that last held the lease, as far as this node knows.
    pub fn last_site(&self) -> Option<&SiteId> {
        self.last_site.as_ref()
    }

    /// When this node's authority ends unless it is renewed.
    pub fn fence_at(&self) -> Option<Uptime> {
        match self.role {
            Role::Holder { fence_at, .. } => Some(fence_at),
            Role::Standby { .. } | Role::Releasing { .. } => None,
        }
    }

    /// Gives the lease up in favour of a site. From this moment the node may not command,
    /// whether or not the store ever hears of it. Returns false if it does not hold the
    /// lease.
    pub fn release(&mut self, now: Uptime, to: SiteId) -> bool {
        let Role::Holder { epoch, .. } = self.role else {
            return false;
        };
        info!(node = %self.config.node, epoch, %to, "lease released");
        self.role = Role::Releasing { epoch, to };
        // Whatever is under way was about keeping it.
        self.in_flight = None;
        self.next_send = now;
        true
    }

    /// The next request for the store, if one is due.
    ///
    /// While `may_acquire` is false the node does not compete for the lease (INV-24). It
    /// keeps one that it holds.
    pub fn poll(&mut self, now: Uptime, may_acquire: bool) -> Option<StoreRequest> {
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
        let standby = matches!(self.role, Role::Standby { .. });
        let unheard = self.unheard.take().filter(|_| standby);
        if let Some(epoch) = unheard.filter(|_| !may_acquire) {
            if epoch == 0 {
                // It can neither take the lease up nor name it to give it back.
                self.next_send = now + self.config.read_every;
                return None;
            }
            // It may not have the lease (INV-24), and nobody else can until it has run out. So
            // it goes back at once, to the nodes of this site first.
            info!(node = %self.config.node, epoch, "lease given back; this node is not ready for it");
            let to = self.config.site.clone();
            self.role = Role::Releasing { epoch, to };
        }
        let take_up = unheard.is_some() && may_acquire;
        let op = match &self.role {
            Role::Holder { epoch, .. } => StoreOp::Renew {
                lease: self.lease,
                epoch: *epoch,
            },
            // The lease is this node's own already: asking again tells the epoch and the time left.
            Role::Standby { free_since }
                if take_up
                    || free_since
                        .is_some_and(|since| may_acquire && now >= since + self.patience()) =>
            {
                StoreOp::Acquire {
                    lease: self.lease,
                    node: self.config.node.clone(),
                    site: self.config.site.clone(),
                    ttl: self.config.ttl,
                    above: self.seen,
                }
            }
            Role::Standby { .. } => StoreOp::Read,
            Role::Releasing { epoch, to } => StoreOp::Release {
                lease: self.lease,
                epoch: *epoch,
                to: to.clone(),
            },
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
                self.has_seen(*epoch);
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
            StoreOutcome::Held { lease, epoch, .. } if *lease == self.lease => {
                // An acquire succeeded but its reply never arrived. The next request takes the
                // lease up and learns the time left, or gives it back if this node may not have
                // it by then.
                self.has_seen(*epoch);
                self.unheard = Some(*epoch);
                self.next_send = now;
                None
            }
            StoreOutcome::Held { site, epoch, .. } => {
                // The event log does not have every epoch. One in which operators did nothing is
                // known from here only.
                self.has_seen(*epoch);
                self.last_site = Some(site.clone());
                self.reserved_for = None;
                if acquires {
                    // etcd may have started a lease under this ID before it found the key
                    // taken. That lease is running out already, so it must not be used.
                    self.new_lease_id();
                }
                self.stand_by(None, now + self.config.read_every)
            }
            StoreOutcome::Free { reserved_for } => {
                self.reserved_for = reserved_for.clone();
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

    /// How long this node leaves a free lease to nodes that should have it first: those at
    /// the site it was released to, or those nearest the last holder.
    fn patience(&self) -> Duration {
        if let Some(site) = &self.reserved_for {
            return if *site == self.config.site {
                Duration::ZERO
            } else {
                self.config.reserved_delay
            };
        }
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
        let released = matches!(self.role, Role::Releasing { .. });
        self.role = Role::Standby { free_since };
        self.next_send = next_send;
        if held {
            warn!(node = %self.config.node, "lease lost");
        }
        if held || released {
            // That tenure is over for good. The next one needs its own ID.
            self.new_lease_id();
        }
        held.then_some(LeaseEvent::Lost)
    }

    fn new_lease_id(&mut self) {
        self.unheard = None;
        self.lease = LeaseId(self.lease.0.wrapping_add(1));
    }
}
