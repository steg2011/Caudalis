//! Follows what the database says this node should run (spec 011, A6 to A8).

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use caudalis_core::{Course, RoadSource, Setting, Source, Staged};
use caudalis_db::{Assigned, Database, Session, Standing};
use caudalis_host::Clock;
use caudalis_node::{NodeEvent, NodeHandle, Stopped};
use caudalis_proto::{DeviceId, SiteId, Uptime};
use tracing::{info, warn};

use crate::{Loaded, Versions};

/// How often to ask the database.
const EVERY: Duration = Duration::from_secs(2);

/// How long nobody may know which site is in control until people are told that a version waits.
const WORRIES: Duration = Duration::from_secs(30);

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
    /// Since when a version waits because nobody knows which site is in control.
    pub unknown: Option<Uptime>,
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
        if self.tell(None, false).await.is_err() {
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

    /// Tells the core and the operators what this node runs and why it is not something else:
    /// what it has refused for good, or else what it `waits` for. That is as it should be if a
    /// version is only `staged`.
    async fn tell(&self, waits: Option<(u64, String)>, staged: bool) -> Result<(), Stopped> {
        let Course { now, known } = self.versions.course();
        // Whoever's version it is.
        let refused = [known.ours, known.other].into_iter();
        let mut refused = refused.filter_map(|source| self.versions.refusal(source));
        let refused = refused.next().map(|r| (r.version, r.problem.clone()));
        let source = RoadSource {
            assignment: now.ours.serial,
            version: now.ours.version,
            other_site: known.other.version,
            settled: self.versions.settled(),
            kept: self.versions.kept().keys().cloned().collect(),
            signs: Some(self.loaded.signs.clone()),
            waits: refused.is_none() && staged,
            missed: refused.or(waits),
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
        let mut course = self.versions.course();
        let told = Setting {
            ours: source(&standing, Some(&self.site)),
            other: source(&standing, self.other.as_ref()),
        };
        let mut waits = course.hear(told).then(|| {
            let problem = "the database knows only an older assignment than this node";
            (told.ours.version, problem.to_owned())
        });
        for source in course.sources() {
            if source.version > 0 && !self.versions.has(source) {
                let text = session.road(source.version).await?;
                self.versions.keep(source, &text)?;
            }
        }
        let may = self.handle.ask(|core, _| core.may_take_staged()).await?;
        let (mut next, mut held) = course.next(refused_by(&self.versions), may);
        if next != self.versions.course()
            && let Err(why) = self.take(next, since).await?
        {
            // Control has come in this moment.
            (next, held) = course.next(refused_by(&self.versions), Err(why));
            let _ = self.take(next, since).await?;
        }
        // Right after a start nobody knows yet, and that need not worry anybody.
        let uptime = self.clock.now().uptime;
        match held {
            Some(Staged::Unknown) => _ = self.unknown.get_or_insert(uptime),
            _ => self.unknown = None,
        }
        let unknown = self
            .unknown
            .is_some_and(|since| uptime.since(since) >= WORRIES);
        let problem = match held {
            Some(Staged::InControl) => Some(
                "its site is in control, so this waits until control has passed to the other \
                 site, or until that has the version too",
            ),
            Some(Staged::Unknown) if unknown => Some(
                "nobody knows which site is in control, because etcd does not answer, so this \
                 waits",
            ),
            _ => None,
        };
        if let Some(problem) = problem {
            waits = Some((course.known.ours.version, problem.to_owned()));
        }
        self.let_go().await?;
        self.tell(waits, held == Some(Staged::InControl)).await?;
        Ok(())
    }

    /// Has the node run this. If it has a reason not to, nothing changes.
    async fn take(
        &mut self,
        next: Course,
        since: &mut Uptime,
    ) -> Result<Result<(), Staged>, Trouble> {
        let loaded = match self.versions.load(&next) {
            Ok(loaded) => loaded,
            Err(error) => {
                warn!(%error, "a version of the road is refused");
                self.versions.refuse(error.source, error.to_string())?;
                return Ok(Ok(()));
            }
        };
        let old = self.versions.clone();
        let before = old.course();
        // First on disk: if the program stops from here on, it is because of this.
        self.versions.begin(next, &self.loaded, &loaded)?;
        // Assigned anew, it may be the same version.
        let another = next.now.ours.version != before.now.ours.version;
        let road = another.then(|| loaded.road.clone());
        let routes = self.versions.routes(&loaded);
        let staged = next.is_staged(&before);
        if let Err(why) = self.handle.load_road(road, routes, staged).await? {
            self.versions = old;
            self.versions.save()?;
            return Ok(Err(why));
        }
        self.loaded = loaded;
        if next.now.ours != before.now.ours {
            self.handle.tell(NodeEvent::RoadTaken {
                version: self.loaded.road.version,
                assignment: next.now.ours.serial,
            });
        }
        if next.now != before.now {
            *since = self.clock.now().uptime;
        }
        Ok(Ok(()))
    }

    /// Forgets the way to signs that nobody holds any more and that no version has.
    async fn let_go(&mut self) -> Result<(), Trouble> {
        if self.versions.kept().is_empty() {
            return Ok(());
        }
        let moved = |sign: &DeviceId| self.loaded.routes.contains_key(sign);
        let kept = self.versions.kept().keys();
        let kept: Vec<_> = kept.map(|sign| (sign.clone(), moved(sign))).collect();
        let known = self.versions.course().known;
        let mut assigned = BTreeMap::from([(self.site.clone(), known.ours.serial)]);
        assigned.extend(self.other.clone().map(|site| (site, known.other.serial)));
        let free = self
            .handle
            .ask(move |core, now| {
                let kept = kept.iter().map(|(sign, moved)| (sign, *moved));
                core.let_go(now.uptime, kept, &assigned)
            })
            .await?;
        if !free.is_empty() {
            info!(signs = ?free, "nobody holds these signs any more, so the old way is forgotten");
            self.versions.let_go(&free)?;
            let routes = self.versions.routes(&self.loaded);
            let _ = self.handle.load_road(None, routes, false).await?;
        }
        Ok(())
    }
}

fn refused_by(versions: &Versions) -> impl Fn(Source) -> bool {
    |source| versions.refusal(source).is_some()
}

fn source(standing: &Standing, site: Option<&SiteId>) -> Source {
    let assigned = site.and_then(|site| standing.get(site));
    let Assigned {
        serial, version, ..
    } = assigned.copied().unwrap_or_default();
    Source { serial, version }
}
