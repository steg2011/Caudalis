//! The lease store on etcd (ADR 0002).
//!
//! What belongs here: turning a request of the lease manager into etcd calls whose result
//! means exactly what `caudalis_lease::StoreOp` says.
//!
//! What does not: any decision about the lease. When to ask, whom to ask next and when to
//! stop commanding is up to the lease manager.
//!
//! Needs etcd 3.5.10 or later (spec 005, A6). Before that, a member that is no longer leader
//! can still confirm a keep-alive.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use caudalis_host::{Pem, Tls, TlsError};
use caudalis_lease::{LeaseId, Scope, StoreOp, StoreOutcome, StoreReply, StoreRequest};
use caudalis_proto::lease::Holder;
use caudalis_proto::{Message, NodeId, SiteId};
use etcd_client::{
    Certificate, Client, Compare, CompareOp, ConnectOptions, GetOptions, Identity,
    LeaseGrantOptions, PutOptions, TlsOptions, Txn, TxnOp, TxnOpResponse,
};
use tracing::{debug, error};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
/// A connection that is dead without having been closed is noticed after twice this.
const PING_EVERY: Duration = Duration::from_millis(500);
/// How often to try to take a free lease again if another node changed the epoch meanwhile.
const MAX_TRIES: u32 = 3;

/// Says which installation the lease store belongs to, as text. Whoever takes a lease first
/// writes it, and nobody ever changes it.
const MARK: &str = "caudalis/installation";
/// Where all leases are.
const LEASES: &str = "caudalis/lease/";

/// The installation that a node belongs to. Every node of it must say the same, or two of them
/// could hold different leases for the same signs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    /// For development. May run unsigned plugins, so it must never hold the lease of a
    /// production network (ADR 0010).
    pub lab: bool,
    /// Its name.
    pub network: String,
}

impl Installation {
    fn mark(&self) -> String {
        let kind = if self.lab { "lab" } else { "production" };
        format!("{kind} {}", self.network)
    }
}

/// Why a member gave no answer.
#[derive(Debug, thiserror::Error)]
pub enum EtcdError {
    /// etcd, or the way to it, failed.
    #[error(transparent)]
    Etcd(#[from] etcd_client::Error),
    /// A lease ID that etcd cannot hold.
    #[error("lease ID {0} is zero or above the highest of etcd")]
    LeaseId(u64),
    /// A value that this release cannot read.
    #[error("the value of {0} is not ours")]
    Foreign(&'static str),
    /// etcd left something out of a reply.
    #[error("incomplete reply")]
    Incomplete,
    /// Others kept changing the epoch.
    #[error("too many others are taking the lease")]
    Contended,
    /// A lab node at the store of a production network, the other way round, or another network.
    #[error("the lease store is of another installation")]
    OtherInstallation,
    /// The files with the certificates cannot be used.
    #[error(transparent)]
    Tls(#[from] TlsError),
    /// There is no such member in the configuration.
    #[error("no endpoint {0}")]
    NoEndpoint(usize),
}

/// The members of an etcd cluster as one node sees them.
#[derive(Clone)]
pub struct EtcdStore {
    /// One client each, so that the lease manager decides whom to ask.
    members: Vec<Endpoint>,
    tls: Option<Tls>,
    installation: Installation,
    /// The last member to answer has the mark of another installation. Shared by all clones.
    foreign: Arc<AtomicBool>,
}

#[derive(Clone)]
struct Endpoint {
    url: String,
    /// Shared by all clones, and replaced when the certificates have changed.
    client: Arc<Mutex<(Client, Option<Pem>)>>,
}

/// A connection to a member, which is made when it is first used.
async fn connect(url: &str, pem: Option<&Pem>) -> Result<Client, EtcdError> {
    let mut options = ConnectOptions::new()
        .with_connect_timeout(CONNECT_TIMEOUT)
        .with_keep_alive(PING_EVERY, PING_EVERY)
        .with_keep_alive_while_idle(true)
        .with_require_leader(true);
    if let Some(pem) = pem {
        options = options.with_tls(
            TlsOptions::new()
                .ca_certificate(Certificate::from_pem(&pem.authorities))
                .identity(Identity::from_pem(&pem.certificate, &pem.key)),
        );
    }
    Ok(Client::connect([url], Some(options)).await?)
}

impl EtcdStore {
    /// Prepares a connection to each endpoint, given as URLs with the nearest first. Does
    /// not wait for any of them.
    pub async fn new(
        endpoints: &[String],
        installation: Installation,
        tls: Option<Tls>,
    ) -> Result<Self, EtcdError> {
        let pem = tls.as_ref().map(Tls::read).transpose()?;
        let mut members = Vec::new();
        for url in endpoints {
            let client = connect(url, pem.as_ref()).await?;
            members.push(Endpoint {
                url: url.clone(),
                client: Arc::new(Mutex::new((client, pem.clone()))),
            });
        }
        Ok(Self {
            members,
            tls,
            installation,
            foreign: Arc::default(),
        })
    }

    /// Is this the lease store of another installation, as far as the last answer shows? Then it
    /// gives no answers.
    pub fn is_foreign(&self) -> bool {
        self.foreign.load(Ordering::Relaxed)
    }

    /// How many members there are to ask.
    pub fn members(&self) -> usize {
        self.members.len()
    }

    /// Carries out a request. Gives no reply if it is not certain what etcd did; the lease
    /// manager then asks again.
    pub async fn ask(&self, request: &StoreRequest) -> Option<StoreReply> {
        match self.perform(request).await {
            Ok(outcome) => {
                self.foreign.store(false, Ordering::Relaxed);
                Some(StoreReply {
                    id: request.id,
                    outcome,
                })
            }
            Err(error @ EtcdError::OtherInstallation) => {
                // Said once, when it is found.
                if !self.foreign.swap(true, Ordering::Relaxed) {
                    error!(installation = ?self.installation, %error);
                }
                None
            }
            Err(error @ EtcdError::Etcd(_)) => {
                debug!(endpoint = request.endpoint, %error, "etcd did not answer");
                if let Err(error) = self.look_at_files(request.endpoint).await {
                    error!(endpoint = request.endpoint, %error, "certificates");
                }
                None
            }
            Err(error) => {
                error!(endpoint = request.endpoint, %error, "lease store");
                None
            }
        }
    }

    /// Connects anew to a member that did not answer, if the certificates have been replaced.
    async fn look_at_files(&self, endpoint: usize) -> Result<(), EtcdError> {
        let (Some(tls), Some(member)) = (&self.tls, self.members.get(endpoint)) else {
            return Ok(());
        };
        let pem = Some(tls.read()?);
        if locked(&member.client).1 != pem {
            let client = connect(&member.url, pem.as_ref()).await?;
            *locked(&member.client) = (client, pem);
        }
        Ok(())
    }

    async fn perform(&self, request: &StoreRequest) -> Result<StoreOutcome, EtcdError> {
        let member = self.members.get(request.endpoint);
        let member = member.ok_or(EtcdError::NoEndpoint(request.endpoint))?;
        let client = locked(&member.client).0.clone();
        let mut member = Member {
            client,
            mark: self.installation.mark(),
            lab: self.installation.lab,
            keys: Keys::new(&request.scope),
        };
        match &request.op {
            StoreOp::Read => Ok(member.read().await?.outcome()),
            StoreOp::Acquire {
                lease,
                node,
                site,
                ttl,
                above,
            } => member.acquire(*lease, node, site, *ttl, *above).await,
            StoreOp::Renew { lease, epoch } => member.renew(*lease, *epoch).await,
            StoreOp::Release { lease, epoch, to } => member.release(*lease, *epoch, to).await,
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing that is done under the lock can leave it half done.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The keys of one lease.
struct Keys {
    /// Present while somebody holds it, and attached to their etcd lease. A [`Holder`].
    holder: String,
    /// The last tenure. Never deleted, as it carries the epoch on. A [`Holder`].
    last: String,
    /// The site it was released to, as text, until somebody takes it.
    reserved: String,
}

impl Keys {
    fn new(scope: &Scope) -> Self {
        let key = |name| format!("caudalis/lease/{}/{name}", scope.0);
        Self {
            holder: key("holder"),
            last: key("last"),
            reserved: key("reserved"),
        }
    }
}

/// Everything about one lease at one moment.
struct State {
    holder: Option<(LeaseId, Holder)>,
    epoch: u64,
    /// When the epoch was last changed, or zero.
    epoch_revision: i64,
    reserved_for: Option<SiteId>,
    /// The store has the mark of this installation. It has none before the first lease.
    marked: bool,
}

impl State {
    fn outcome(&self) -> StoreOutcome {
        match &self.holder {
            Some((lease, holder)) => StoreOutcome::Held {
                lease: *lease,
                site: SiteId::new(&holder.site_id),
                epoch: holder.epoch,
            },
            None => StoreOutcome::Free {
                reserved_for: self.reserved_for.clone(),
            },
        }
    }

    fn is_held_by(&self, lease: LeaseId, epoch: u64) -> bool {
        let holder = self.holder.as_ref();
        holder.is_some_and(|(id, holder)| *id == lease && holder.epoch == epoch)
    }
}

struct Member {
    client: Client,
    /// The mark of this node's installation.
    mark: String,
    lab: bool,
    keys: Keys,
}

impl Member {
    /// Reads all of it in one transaction, which needs a quorum. Fails if the store is not ours.
    async fn read(&mut self) -> Result<State, EtcdError> {
        let Keys {
            holder,
            last,
            reserved,
        } = &self.keys;
        let gets = [holder, last, reserved].map(|key| TxnOp::get(key.as_str(), None));
        let any = GetOptions::new()
            .with_prefix()
            .with_limit(1)
            .with_keys_only();
        let gets = gets.into_iter().chain([
            TxnOp::get(MARK, None),
            // Whether anybody has ever held a lease here.
            TxnOp::get(LEASES, Some(any)),
        ]);
        let gets: Vec<_> = gets.collect();
        let reply = self.client.txn(Txn::new().and_then(gets)).await?;
        let mut values = Vec::new();
        for reply in reply.op_responses() {
            let TxnOpResponse::Get(reply) = reply else {
                return Err(EtcdError::Incomplete);
            };
            values.push(reply.kvs().first().cloned());
        }
        let [holder, last, reserved, mark, used] =
            <[_; 5]>::try_from(values).map_err(|_| EtcdError::Incomplete)?;
        // Leases without a mark are from a release that wrote none, or somebody has removed it.
        // They may be those of real signs.
        let ours = match &mark {
            Some(mark) => mark.value() == self.mark.as_bytes(),
            None => used.is_none() || !self.lab,
        };
        if !ours {
            return Err(EtcdError::OtherInstallation);
        }
        let decode = |value: &[u8], what| Holder::decode(value).map_err(|_| foreign(what));
        let holder = match holder {
            Some(kv) => Some((
                LeaseId(kv.lease() as u64),
                decode(kv.value(), "the holder key")?,
            )),
            None => None,
        };
        let (epoch, epoch_revision) = match last {
            Some(kv) => (
                decode(kv.value(), "the epoch key")?.epoch,
                kv.mod_revision(),
            ),
            None => (0, 0),
        };
        let reserved_for = match reserved {
            Some(kv) => Some(SiteId::new(
                kv.value_str().map_err(|_| foreign("the reserved key"))?,
            )),
            None => None,
        };
        Ok(State {
            holder,
            epoch,
            epoch_revision,
            reserved_for,
            marked: mark.is_some(),
        })
    }

    async fn acquire(
        &mut self,
        lease: LeaseId,
        node: &NodeId,
        site: &SiteId,
        ttl: Duration,
        above: u64,
    ) -> Result<StoreOutcome, EtcdError> {
        let id = etcd_id(lease)?;
        let mut remaining = None;
        for _ in 0..MAX_TRIES {
            let state = self.read().await?;
            match state.holder {
                // An earlier copy of this request succeeded. Its TTL runs since then.
                Some((holder, tenure)) if holder == lease => {
                    let remaining = self.remaining(id).await?;
                    return Ok(StoreOutcome::Granted {
                        epoch: tenure.epoch,
                        remaining,
                    });
                }
                // An etcd lease that was started below for nothing runs out by itself.
                Some(_) => return Ok(state.outcome()),
                None => {}
            }
            let left = match remaining {
                Some(left) => left,
                None => self.grant(id, ttl).await?,
            };
            remaining = Some(left);
            let epoch = state.epoch.max(above).saturating_add(1);
            let holder = Holder {
                epoch,
                node_id: node.as_str().to_owned(),
                site_id: site.as_str().to_owned(),
            };
            let holder = holder.encode_to_vec();
            let Keys {
                holder: holder_key,
                last,
                reserved,
            } = &self.keys;
            let is = CompareOp::Equal;
            let mark = if state.marked {
                Compare::value(MARK, is, self.mark.as_str())
            } else {
                Compare::version(MARK, is, 0)
            };
            let unchanged = [
                Compare::version(holder_key.as_str(), is, 0),
                Compare::mod_revision(last.as_str(), is, state.epoch_revision),
                mark,
            ];
            let with_lease = PutOptions::new().with_lease(id);
            let take = [
                TxnOp::put(holder_key.as_str(), holder.clone(), Some(with_lease)),
                TxnOp::put(last.as_str(), holder, None),
                TxnOp::delete(reserved.as_str(), None),
                TxnOp::put(MARK, self.mark.as_str(), None),
            ];
            let take = Txn::new().when(unchanged).and_then(take);
            if self.client.txn(take).await?.succeeded() {
                return Ok(StoreOutcome::Granted {
                    epoch,
                    remaining: left,
                });
            }
        }
        Err(EtcdError::Contended)
    }

    /// Starts an etcd lease, or finds that an earlier copy of the request did. Returns the
    /// time left, never more than there is.
    async fn grant(&mut self, id: i64, ttl: Duration) -> Result<Duration, EtcdError> {
        let seconds = ttl.as_millis().div_ceil(1_000) as i64;
        let options = LeaseGrantOptions::new().with_id(id);
        match self.client.lease_grant(seconds, Some(options)).await {
            Ok(granted) => Ok(whole_seconds(granted.ttl())),
            // It says so in words only.
            Err(etcd_client::Error::GRpcStatus(status))
                if status.message().contains("lease already exists") =>
            {
                self.remaining(id).await
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The time an etcd lease has left, rounded down by etcd to a whole second. Zero if it
    /// has run out.
    async fn remaining(&mut self, id: i64) -> Result<Duration, EtcdError> {
        let status = self.client.lease_time_to_live(id, None).await?;
        Ok(whole_seconds(status.ttl()))
    }

    async fn renew(&mut self, lease: LeaseId, epoch: u64) -> Result<StoreOutcome, EtcdError> {
        let id = etcd_id(lease)?;
        // This sends one keep-alive, but does not pass on the TTL that etcd replies with. A
        // second one does.
        let (mut keeper, mut replies) = match self.client.lease_keep_alive(id).await {
            Ok(stream) => stream,
            Err(etcd_client::Error::LeaseKeepAliveError(_)) => return Ok(StoreOutcome::NotHeld),
            Err(error) => return Err(error.into()),
        };
        keeper.keep_alive().await?;
        let reply = replies.message().await?.ok_or(EtcdError::Incomplete)?;
        // The keep-alive checks nothing but that the etcd lease exists.
        if reply.ttl() <= 0 || !self.read().await?.is_held_by(lease, epoch) {
            return Ok(StoreOutcome::NotHeld);
        }
        Ok(StoreOutcome::Renewed {
            remaining: whole_seconds(reply.ttl()),
        })
    }

    async fn release(
        &mut self,
        lease: LeaseId,
        epoch: u64,
        to: &SiteId,
    ) -> Result<StoreOutcome, EtcdError> {
        let id = etcd_id(lease)?;
        let state = self.read().await?;
        if !state.is_held_by(lease, epoch) {
            return Ok(StoreOutcome::NotHeld);
        }
        let Keys {
            holder,
            last,
            reserved,
        } = &self.keys;
        let is = CompareOp::Equal;
        let unchanged = [
            Compare::lease(holder.as_str(), is, id),
            Compare::mod_revision(last.as_str(), is, state.epoch_revision),
        ];
        let give_up = [
            TxnOp::delete(holder.as_str(), None),
            TxnOp::put(reserved.as_str(), to.as_str(), None),
        ];
        let give_up = Txn::new().when(unchanged).and_then(give_up);
        // The etcd lease has nothing attached now, and runs out by itself.
        Ok(if self.client.txn(give_up).await?.succeeded() {
            StoreOutcome::Free {
                reserved_for: Some(to.clone()),
            }
        } else {
            StoreOutcome::NotHeld
        })
    }
}

fn foreign(what: &'static str) -> EtcdError {
    EtcdError::Foreign(what)
}

/// etcd's IDs are positive and signed. Zero would have etcd choose one.
fn etcd_id(lease: LeaseId) -> Result<i64, EtcdError> {
    let id = i64::try_from(lease.0).ok().filter(|id| *id > 0);
    id.ok_or(EtcdError::LeaseId(lease.0))
}

fn whole_seconds(ttl: i64) -> Duration {
    Duration::from_secs(ttl.try_into().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ids_that_etcd_can_hold() {
        assert!(matches!(etcd_id(LeaseId(7)), Ok(7)));
        for bad in [0, 1 << 63, u64::MAX] {
            assert!(matches!(etcd_id(LeaseId(bad)), Err(EtcdError::LeaseId(_))));
        }
    }

    #[test]
    fn a_lease_that_has_run_out_has_no_time_left() {
        // etcd says -1.
        assert_eq!(whole_seconds(-1), Duration::ZERO);
        assert_eq!(whole_seconds(2), Duration::from_secs(2));
    }
}
