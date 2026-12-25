use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use caudalis_etcd::EtcdStore;
use caudalis_host::Metrics;
use caudalis_lease::{Scope, StoreOp, StoreRequest};
use tokio::task::JoinSet;

/// How often to ask each member.
const EVERY: Duration = Duration::from_secs(5);
/// How long to wait for one.
const ANSWER: Duration = Duration::from_secs(1);

/// Knows which members of the lease store answer. The lease manager asks only until one does, so
/// it does not notice that the others are gone, and that the next loss would leave no quorum.
///
/// It is for people only. Nothing here decides about control.
pub(crate) struct Members {
    all: Vec<(String, Arc<AtomicBool>)>,
    /// Ends with this.
    _asking: JoinSet<()>,
}

impl Members {
    /// Asks from now on. Call it within a Tokio runtime.
    pub fn watch(urls: &[String], store: &EtcdStore, scope: &Scope) -> Self {
        let mut asking = JoinSet::new();
        let mut all = Vec::new();
        for (endpoint, url) in urls.iter().enumerate() {
            let answers = Arc::new(AtomicBool::new(false));
            all.push((url.clone(), answers.clone()));
            let store = store.clone();
            let request = StoreRequest {
                id: 0,
                endpoint,
                scope: scope.clone(),
                op: StoreOp::Read,
            };
            asking.spawn(async move {
                loop {
                    let asked = tokio::time::timeout(ANSWER, store.ask(&request));
                    let answered = matches!(asked.await, Ok(Some(_)));
                    answers.store(answered, Ordering::Relaxed);
                    tokio::time::sleep(EVERY).await;
                }
            });
        }
        Self {
            all,
            _asking: asking,
        }
    }

    /// Adds them to a page.
    pub fn tell(&self, page: &mut Metrics) {
        let mut answers = page.gauge(
            "caudalis_lease_store_answers",
            "Whether each member of the lease store answers this node.",
        );
        for (url, answered) in &self.all {
            answers.yes(&[("member", url)], answered.load(Ordering::Relaxed));
        }
    }
}
