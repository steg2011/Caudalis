//! Follows what the database says this node should run (spec 011, A6 to A8).

use std::collections::BTreeSet;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use caudalis_core::RoadSource;
use caudalis_db::{Assigned, Database, Session, Standing};
use caudalis_host::Clock;
use caudalis_node::{NodeHandle, Stopped};
use caudalis_proto::{DeviceId, SiteId, Uptime};
use tracing::{info, warn};

use crate::{Setting, Source, Versions};

/// How often to ask the database.
const EVERY: Duration = Duration::from_secs(2);

/// Keeps a node on the version that its site is to run.
pub struct Follower {
    /// The node.
    pub handle: NodeHandle,
    /// What it has.
    pub versions: Versions,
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
        let assignment = self.versions.now().ours.serial;
        let source = RoadSource { assignment, missed };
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
        let assigned: Vec<_> = ours.into_iter().chain(other).collect();
        self.versions.forget_all_but(&assigned);
        let wanted = self.versions.wanted(ours, other);
        let mut missed = None;
        if wanted != self.versions.now() {
            for source in [wanted.ours, wanted.other] {
                if !self.versions.has(source) {
                    let text = session.road(source.version).await?;
                    self.versions.keep(source, &text)?;
                }
            }
            let waits = self.take(wanted, since).await?;
            missed = waits.map(|why| (wanted.ours.version, why));
        }
        // What was refused for good, whoever's version it is.
        let refused = assigned.iter().find_map(|s| self.versions.refusal(*s));
        let refused = refused.map(|r| (r.version, r.problem.clone()));
        self.tell(refused.or(missed)).await?;
        Ok(())
    }

    /// Has the node run this. Says why not, if that may change.
    async fn take(
        &mut self,
        wanted: Setting,
        since: &mut Uptime,
    ) -> Result<Option<String>, Trouble> {
        let loaded = match self.versions.load(&wanted) {
            Ok(loaded) => loaded,
            Err(error) => {
                warn!(%error, "a version of the road is refused");
                self.versions.refuse(error.source, error.to_string())?;
                return Ok(None);
            }
        };
        let lost = self.handle.would_lose(loaded.routes.clone()).await?;
        if !lost.is_empty() {
            return Ok(Some(in_use(&lost)));
        }
        let before = self.versions.now();
        // First on disk: if the program stops from here on, it is because of this.
        self.versions.begin(wanted)?;
        let road = (wanted.ours != before.ours).then_some(loaded.road);
        if let Err(signs) = self.handle.load_road(road, loaded.routes).await? {
            // Set in this moment.
            self.versions.withdraw(before)?;
            return Ok(Some(in_use(&signs)));
        }
        *since = self.clock.now().uptime;
        Ok(None)
    }
}

fn in_use(signs: &BTreeSet<DeviceId>) -> String {
    let signs: Vec<_> = signs.iter().map(|sign| sign.as_str()).collect();
    let signs = signs.join(", ");
    format!("a plan or an operator has set {signs}, which would be on neither site's road")
}

fn source(standing: &Standing, site: Option<&SiteId>) -> Option<Source> {
    let Assigned {
        serial, version, ..
    } = *standing.get(site?)?;
    Some(Source { serial, version })
}
