use std::time::Duration;

use caudalis_proto::{NodeId, SiteId};

/// What a lease covers. One per installation for now, one per corridor later (ADR 0002).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope(pub String);

/// Identifies one tenure of the lease. Chosen by the client, as etcd allows, so that
/// repeating a request whose reply was lost does no harm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LeaseId(pub u64);

/// An operation on the lease store.
///
/// In etcd terms the lease is a key per scope, attached to an etcd lease, and beside it a
/// counter that holds the epoch. Every operation needs a quorum, reads included.
///
/// etcd has no single call for some of these. An adapter must keep to the following, or the
/// fence can come too late:
///
/// - **Acquire** is a lease grant, then a transaction that writes the key only if it is
///   absent. If the grant answers that the ID exists, the adapter asks how much time that
///   lease has left and reports that, never the full TTL. If the key turns out to be taken,
///   the lease is left to run out. Revoking it could end a tenure: the request may be so late
///   that another copy of it has taken the key since.
/// - **Renew** is a keep-alive, which does not check anything, and after it a linearizable
///   read of the key. The adapter answers `Renewed` only if the key still has this lease ID
///   and this epoch.
/// - **Release** is a transaction that, if the key still has this lease ID and this epoch,
///   deletes it and writes the chosen site under a key beside it. An acquire deletes that
///   key in its own transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreOp {
    /// Who holds the lease?
    Read,
    /// Take the lease if it is free, and increment the epoch in the same transaction.
    Acquire {
        /// Identifies the tenure.
        lease: LeaseId,
        /// Who wants it.
        node: NodeId,
        /// The site that node is at.
        site: SiteId,
        /// How long it lasts without a renewal.
        ttl: Duration,
        /// The highest epoch that the node knows of. The new one is above this too, or a store
        /// that has lost its data would begin again at one (spec 018, A4).
        above: u64,
    },
    /// Restart the TTL.
    ///
    /// The epoch must match as well as the ID. An acquire that was held up on the network
    /// can start a second tenure under the same ID, which the first holder must not renew.
    Renew {
        /// The tenure to extend.
        lease: LeaseId,
        /// Its epoch.
        epoch: u64,
    },
    /// Give the lease up in favour of a site.
    Release {
        /// The tenure to end.
        lease: LeaseId,
        /// Its epoch.
        epoch: u64,
        /// The site that should take over.
        to: SiteId,
    },
}

/// The store's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreOutcome {
    /// Nobody holds the lease.
    Free {
        /// The site it was released to, if that is how it became free.
        reserved_for: Option<SiteId>,
    },
    /// Somebody holds the lease, possibly the caller.
    Held {
        /// The holder's tenure.
        lease: LeaseId,
        /// The holder's site.
        site: SiteId,
        /// The holder's epoch, or 0 if whoever passes this on does not know it. A node that has
        /// heard of it never asks for one that is not higher (INV-04).
        epoch: u64,
    },
    /// The caller holds the lease, either from now or because an earlier copy of this
    /// request succeeded.
    Granted {
        /// The epoch of this tenure.
        epoch: u64,
        /// Time left before it runs out.
        remaining: Duration,
    },
    /// The TTL was restarted.
    Renewed {
        /// Time left before it runs out.
        remaining: Duration,
    },
    /// That tenure is over.
    NotHeld,
}

/// A request for the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreRequest {
    /// Matches the reply to the request.
    pub id: u64,
    /// Which of the node's configured store endpoints to ask.
    pub endpoint: usize,
    /// The lease it concerns.
    pub scope: Scope,
    /// What to do.
    pub op: StoreOp,
}

/// The reply to a [`StoreRequest`]. There is none if the store has no quorum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreReply {
    /// The request's ID.
    pub id: u64,
    /// The answer.
    pub outcome: StoreOutcome,
}
