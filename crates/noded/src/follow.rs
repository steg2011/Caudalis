//! Follows what the database says this node should run (spec 011, A6 to A8).

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use caudalis_core::{RoadSource, Staged};
use caudalis_db::{Assigned, Database, Session, Standing};
use caudalis_host::Clock;
use caudalis_node::{NodeEvent, NodeHandle, Stopped};
use caudalis_proto::{DeviceId, SiteId, Uptime};
use tracing::{info, warn};

use crate::{Loaded, Setting, Source, Versions};

/// How often to ask the database.
const EVERY: Duration = Duration::from_secs(2);

/// Keeps a node on the version that its site is to run.
pub struct Follower {
    /// The node.
    pub handle: NodeHandle,
    /// What it has.
    pub versions: Versions,
    /// What of that it runs with.
    pub loaded: Loaded,
    /// Where to ask. Without it the node keeps what it has.
    pub database: Option<Database>,
    /// The site of the node.
    pub site: SiteId,
    /// The other one, if there is one.
    pub other: Option<SiteId>,
    /// How long a version must work before the node keeps it for good.
    pub trial: Duration,
    /// The time.
    pub clock: Arc<dyn Clock>,
}

/// The node cannot go on without what it was told, but the reason may pass.
type Trouble = Box<dyn Error + Send + Sync>;

impl Follower {
    /// Runs until the node stops.
    pub async fn run(mut self) {
        let mut session = None;
        let mut since = self.clock.now().uptime;
        // What the log has already.
        let mut said = String::new();
        // An earlier start may have left a version. People should know, even without a database.
        let refusal = self.versions.last_refusal();
        let missed = refusal.map(|r| (r.version, r.problem.clone()));
        if self.tell(missed).await.is_err() {
            return;
        }
        loop {
            let now = self.clock.now().uptime;
            if now.since(since) >= self.trial
                && let Err(error) = self.versions.is_good()
            {
                warn!(%error, "cannot save that this version works");
            }
            match self.follow(&mut session, &mut since).await {
                Ok(()) => {
                    if !std::mem::take(&mut said).is_empty() {
                        info!("the database answers");
                    }
                }
                Err(error) if error.is::<Stopped>() => return,
                Err(error) => {
                    session = None;
                    let error = error.to_string();
                    if error != said {
                        warn!(error, "cannot follow the versions of the road");
                        said = error;
                    }
                }
            }
            tokio::time::sleep(EVERY).await;
        }
    }

    async fn tell(&self, missed: Option<(u64, String)>) -> Result<(), Stopped> {
        let source = RoadSource {
            assignment: self.versions.now().ours.serial,
            settled: self.versions.settled(),
            kept: self.versions.kept().keys().cloned().collect(),
            missed,
        };
        self.handle.ask(move |core, _| core.tell_road(source)).await
    }

    async fn follow(
        &mut self,
        session: &mut Option<Session>,
        since: &mut Uptime,
    ) -> Result<(), Trouble> {
        let Some(database) = &self.database else {
            return Ok(());
        };
        let session = match session {
            Some(session) => session,
            none => none.insert(database.connect().await?),
        };
        let standing = session.standing().await?;
        let ours = source(&standing, Some(&self.site));
        let other = source(&standing, self.other.as_ref());
        self.versions.forget_all_but(&[ours, other]);
        let mut missed = None;
        if self.versions.is_behind(ours, other) {
            let problem = "the database knows only an older assignment than this node";
            missed = Some((ours.version, problem.to_owned()));
        }
        let mut wanted = self.versions.wanted(ours, other);
        let staged = ours.version != other.version && ours.serial > other.serial;
        if staged && wanted.ours != self.versions.now().ours {
            let may = self.handle.ask(|core, _| core.may_take_staged()).await?;
            if let Err(why) = may {
                wanted.ours = self.versions.now().ours;
                if why == Staged::InControl {
                    let problem = "its site is in control, so this waits until control has passed \
                                   to the other site, or until that has the version too";
                    missed = Some((ours.version, problem.to_owned()));
                }
            }
        }
        if wanted != self.versions.now() {
            for source in [wanted.ours, wanted.other] {
                if source.version > 0 && !self.versions.has(source) {
                    let text = session.road(source.version).await?;
                    self.versions.keep(source, &text)?;
                }
            }
            self.take(wanted, since).await?;
        }
        self.let_go(ours, other).await?;
        // What was refused for good, whoever's version it is.
        let refused = [ours, other]
            .into_iter()
            .find_map(|s| self.versions.refusal(s));
        let refused = refused.map(|r| (r.version, r.problem.clone()));
        self.tell(refused.or(missed)).await?;
        Ok(())
    }

    /// Has the node run this.
    async fn take(&mut self, wanted: Setting, since: &mut Uptime) -> Result<(), Trouble> {
        let loaded = match self.versions.load(&wanted) {
            Ok(loaded) => loaded,
            Err(error) => {
                warn!(%error, "a version of the road is refused");
                return Ok(self.versions.refuse(error.source, error.to_string())?);
            }
        };
        let before = self.versions.now();
        // First on disk: if the program stops from here on, it is because of this.
        self.versions.begin(wanted, &self.loaded, &loaded)?;
        let road = (wanted.ours != before.ours).then(|| loaded.road.clone());
        let routes = self.versions.routes(&loaded);
        self.loaded = loaded;
        let taken = road.as_ref().map(|road| road.version);
        self.handle.load_road(road, routes).await?;
        if let Some(version) = taken {
            let assignment = wanted.ours.serial;
            self.handle.tell(NodeEvent::RoadTaken {
                version,
                assignment,
            });
        }
        *since = self.clock.now().uptime;
        Ok(())
    }

    /// Forgets the way to signs that nobody holds any more and that no version has.
    async fn let_go(&mut self, ours: Source, other: Source) -> Result<(), Trouble> {
        if self.versions.kept().is_empty() {
            return Ok(());
        }
        let moved = |sign: &DeviceId| self.loaded.routes.contains_key(sign);
        let kept = self.versions.kept().keys();
        let kept: Vec<_> = kept.map(|sign| (sign.clone(), moved(sign))).collect();
        let mut assigned = BTreeMap::from([(self.site.clone(), ours.serial)]);
        assigned.extend(self.other.clone().map(|site| (site, other.serial)));
        let free = self
            .handle
            .ask(move |core, now| {
                let kept = kept.iter().map(|(sign, moved)| (sign, *moved));
                core.let_go(now.uptime, kept, &assigned)
            })
            .await?;
        if !free.is_empty() {
            info!(signs = ?free, "nobody holds these signs any more, which are on no road");
            self.versions.let_go(&free)?;
            let routes = self.versions.routes(&self.loaded);
            self.handle.load_road(None, routes).await?;
        }
        Ok(())
    }
}

fn source(standing: &Standing, site: Option<&SiteId>) -> Source {
    let assigned = site.and_then(|site| standing.get(site));
    let Assigned {
        serial, version, ..
    } = assigned.copied().unwrap_or_default();
    Source { serial, version }
}
