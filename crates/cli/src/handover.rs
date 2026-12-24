//! `caudalis handover`: control goes to a site, if the gate is open.

use std::time::Duration;

use caudalis_host::Clock;
use caudalis_proto::SiteId;
use caudalis_proto::api::{Done, HandOver, NodeStatus};
use tokio::task::JoinSet;

use crate::gate::{Way, notes, reasons, way};
use crate::look::Look;
use crate::{Failure, Nodes, Settings};

/// The node in control calls it off after a few seconds.
const PATIENCE: Duration = Duration::from_secs(15);
/// How often to ask whether control has come.
const LOOK: Duration = Duration::from_millis(50);

pub async fn run(settings: &Settings, clock: &dyn Clock, to: &str) -> Result<String, Failure> {
    let (nodes, to) = (&settings.nodes, SiteId::new(to));
    let look = Look::at(nodes).await;
    if !look.sites().contains(&to) {
        return Err(format!("the settings have no node at site {to}").into());
    }
    let (site, active) = look.in_control()?;
    if *site == to {
        return Ok(format!("site {to} is in control already"));
    }
    let reasons = reasons(&look, active, &to, settings.shadow_steps);
    if !reasons.is_empty() {
        let list = reasons.join("\n  ");
        return Err(format!("control stays at site {site}:\n  {list}").into());
    }
    let way = way(&look, active, &to);
    let mut text = String::new();
    for note in notes(&look, active, &to) {
        text += &format!("note: {note}\n");
    }

    let ask = HandOver {
        to_site: to.as_str().to_owned(),
    };
    let client = nodes
        .all
        .iter()
        .find(|(id, _)| id.as_str() == active.node_id);
    let (_, (_, address)) = client.ok_or("the node in control is not in the settings")?;
    let from = clock.now().uptime;
    let client = nodes.client(address);
    client.post::<Done>("/v1/handover", &ask).await?;
    let taken = tokio::time::timeout(PATIENCE, taken(nodes, &to)).await;
    let Ok(taken) = taken else {
        let now = Look::at(nodes).await;
        let now = match now.in_control() {
            Ok((site, _)) => format!("site {site} is in control"),
            Err(error) => error,
        };
        return Err(format!("site {to} did not take control in {PATIENCE:?}: {now}").into());
    };
    let lasted = clock.now().uptime.since(from).as_secs_f64();
    let (node, epoch) = (taken.node_id, taken.epoch);
    text += &format!(
        "site {to} is in control, {lasted:.1} s after this was asked: node {node}, epoch {epoch}\n"
    );
    text += match way {
        Way::Forward => "Next: `caudalis upgrade`, or `caudalis config finish` for a new road",
        Way::Back => "This was the way back, so the gate was not asked",
        Way::Swap => "Both sites run the same, so the gate was not asked",
    };
    Ok(text)
}

/// Waits until a node of the site is in control.
async fn taken(nodes: &Nodes, site: &SiteId) -> NodeStatus {
    let mut asked = JoinSet::new();
    for (_, address) in nodes.all.values().filter(|(at, _)| at == site) {
        let client = nodes.client(address);
        asked.spawn(async move {
            loop {
                let status = client.get::<NodeStatus>("/v1/status").await;
                if let Ok(status) = status
                    && status.in_control
                {
                    return status;
                }
                tokio::time::sleep(LOOK).await;
            }
        });
    }
    loop {
        match asked.join_next().await {
            Some(Ok(status)) => return status,
            Some(Err(_)) => {}
            // Nobody is left to ask, so the patience of the caller has to end.
            None => std::future::pending().await,
        }
    }
}
