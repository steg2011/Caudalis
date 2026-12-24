use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::Rng;

/// A machine on the simulated network, by name.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Endpoint(Arc<str>);

impl Endpoint {
    /// Names a machine.
    pub fn new(name: impl AsRef<str>) -> Self {
        Self(Arc::from(name.as_ref()))
    }

    /// Its name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Endpoint {
    fn from(name: &str) -> Self {
        Self::new(name)
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a link treats the messages on it.
#[derive(Clone, Copy, Debug)]
pub struct LinkProfile {
    /// Fastest delivery, in milliseconds.
    pub min_ms: u64,
    /// Slowest ordinary delivery. Any spread lets messages overtake each other.
    pub max_ms: u64,
    /// Messages lost, per thousand.
    pub loss: u64,
    /// Messages delivered twice, per thousand.
    pub duplicate: u64,
    /// Messages held up for as long as `stall_ms`, per thousand.
    pub stall: u64,
    /// The longest a stalled message is held.
    pub stall_ms: u64,
}

impl LinkProfile {
    /// Fixed latency and no faults.
    pub const fn steady(ms: u64) -> Self {
        Self {
            min_ms: ms,
            max_ms: ms,
            loss: 0,
            duplicate: 0,
            stall: 0,
            stall_ms: 0,
        }
    }
}

/// The simulated network: latency and faults per link, and links that are cut.
#[derive(Clone, Debug)]
pub struct Network {
    default: LinkProfile,
    links: BTreeMap<(Endpoint, Endpoint), LinkProfile>,
    cut: BTreeSet<(Endpoint, Endpoint)>,
}

impl Network {
    /// Creates a network where every link has the same profile.
    pub fn new(default: LinkProfile) -> Self {
        Self {
            default,
            links: BTreeMap::new(),
            cut: BTreeSet::new(),
        }
    }

    /// Sets the profile of a link, in both directions.
    pub fn set_link(&mut self, a: &Endpoint, b: &Endpoint, profile: LinkProfile) {
        self.links.insert((a.clone(), b.clone()), profile);
        self.links.insert((b.clone(), a.clone()), profile);
    }

    /// Gives every link the same profile. Cuts stay cut.
    pub fn set_all(&mut self, profile: LinkProfile) {
        self.default = profile;
        self.links.clear();
    }

    /// Cuts a link, in both directions. Messages on it are lost, including any in flight.
    pub fn cut(&mut self, a: &Endpoint, b: &Endpoint) {
        self.cut.insert((a.clone(), b.clone()));
        self.cut.insert((b.clone(), a.clone()));
    }

    /// Repairs a link.
    pub fn heal(&mut self, a: &Endpoint, b: &Endpoint) {
        self.cut.remove(&(a.clone(), b.clone()));
        self.cut.remove(&(b.clone(), a.clone()));
    }

    /// Can a message get from one machine to the other at this moment?
    pub fn connected(&self, from: &Endpoint, to: &Endpoint) -> bool {
        !self.cut.contains(&(from.clone(), to.clone()))
    }

    /// When each copy of a message sent now would arrive. Empty if it is lost. A machine
    /// always reaches itself.
    pub fn deliveries(&self, rng: &mut Rng, from: &Endpoint, to: &Endpoint) -> Vec<Duration> {
        if from == to {
            return vec![Duration::ZERO];
        }
        let link = self
            .links
            .get(&(from.clone(), to.clone()))
            .unwrap_or(&self.default);
        if !self.connected(from, to) || rng.chance(link.loss) {
            return Vec::new();
        }
        let copies = if rng.chance(link.duplicate) { 2 } else { 1 };
        (0..copies)
            .map(|_| {
                let mut ms = rng.between(link.min_ms, link.max_ms);
                if rng.chance(link.stall) {
                    ms += rng.between(0, link.stall_ms);
                }
                Duration::from_millis(ms)
            })
            .collect()
    }
}
