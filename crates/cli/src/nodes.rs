use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use caudalis_api::Client;
use caudalis_proto::api::NodeStatus;
use caudalis_proto::{NodeId, SiteId};

use crate::Failure;

/// A node that takes longer is as good as gone.
const PATIENCE: Duration = Duration::from_secs(3);

/// The nodes and how to talk to them.
#[derive(Debug, Default)]
pub struct Nodes {
    /// The site of each node, and the address of its operator API.
    pub all: BTreeMap<NodeId, (SiteId, String)>,
    /// Whom to believe that they are a node. `None` for plain HTTP.
    pub authorities: Option<PathBuf>,
    /// The token of an operator.
    pub token: String,
}

impl Nodes {
    /// Talks to one node.
    pub fn client(&self, address: &str) -> Client {
        let client = Client::new(address, self.token.clone());
        match &self.authorities {
            Some(authorities) => client.trusting(authorities),
            None => client,
        }
    }

    /// Asks every node at once how it is.
    pub async fn ask(&self) -> BTreeMap<NodeId, Result<NodeStatus, String>> {
        let mut asked = tokio::task::JoinSet::new();
        for (id, (_, address)) in &self.all {
            let (id, client) = (id.clone(), self.client(address));
            asked.spawn(async move {
                let status = client.get::<NodeStatus>("/v1/status");
                let status = match tokio::time::timeout(PATIENCE, status).await {
                    Ok(status) => status.map_err(|error| error.to_string()),
                    Err(_) => Err("no answer".to_owned()),
                };
                (id, status)
            });
        }
        // Whoever is missing here panicked, which `Client` does not.
        asked.join_all().await.into_iter().collect()
    }

    /// The node in control. An error if that is not known for certain.
    pub async fn in_control(&self) -> Result<NodeStatus, Failure> {
        let mut problems = String::new();
        let mut found: Vec<NodeStatus> = Vec::new();
        for (id, status) in self.ask().await {
            match status {
                Ok(status) if status.in_control => found.push(status),
                Ok(_) => {}
                Err(error) => problems += &format!("\n  {id}: {error}"),
            }
        }
        // During a handover two may say so, one of them a moment too late.
        match <[NodeStatus; 1]>::try_from(found) {
            Ok([status]) => Ok(status),
            Err(found) if found.is_empty() => {
                Err(format!("no node says that it is in control{problems}").into())
            }
            Err(_) => Err("control is just changing. Try again".into()),
        }
    }

    /// The site that is not this one.
    pub fn other_than(&self, site: &SiteId) -> Result<SiteId, Failure> {
        let mut sites = self.all.values().map(|(site, _)| site);
        let other = sites.find(|other| *other != site).cloned();
        other.ok_or_else(|| format!("there is no other site than {site}").into())
    }
}
