//! The program of a site node. Its first argument, or `CAUDALIS_CONFIG`, names the
//! configuration file, which `deploy/config/node.conf` explains.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use caudalis_api::{Api, ApiConfig, Operators};
use caudalis_host::{Clock, Health, SystemClock, run_program, start_logging};
use caudalis_node::{NodeHandle, bus_users, start};
use caudalis_noded::{Follower, Versions, read_config};
use tracing::warn;

const LOOK_EVERY: Duration = Duration::from_secs(1);

type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    run_program(run, |config| {
        let mut config = read_config(config)?;
        let (_, loaded) = Versions::look(config.versions, config.road)?;
        config.node.routes = loaded.routes;
        Ok(bus_users(&config.node))
    })
}

/// Reads a file, and names it in the error.
fn read<T, E: std::fmt::Display>(
    file: &Path,
    parse: impl FnOnce(&str) -> Result<T, E>,
) -> Result<T, Failure> {
    let name = file.display();
    let text = std::fs::read_to_string(file).map_err(|error| format!("{name}: {error}"))?;
    parse(&text).map_err(|error| format!("{name}: {error}").into())
}

fn run(config: &str) -> Result<(), Failure> {
    let mut config = read_config(config)?;
    let api = ApiConfig {
        listen: config.api,
        tls: config.api_tls,
        operators: read(&config.operators, str::parse::<Operators>)?,
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone());
    match &config.node.tls {
        // A mistake in the files is told now, and not only when there is a bus.
        Some(tls) => _ = tls.client()?,
        None => warn!("no TLS: anybody on the way can take control. For tests only"),
    }
    let (versions, loaded) = Versions::start(config.versions, config.road)?;
    (config.node.road, config.node.routes) = (loaded.road, loaded.routes);
    let sites: BTreeSet<_> = config.node.nodes.values().map(|n| n.site.clone()).collect();
    let site = config
        .node
        .nodes
        .get(&config.node.id)
        .map(|n| n.site.clone());
    let site = site.ok_or("this node is not in the list of nodes")?;
    let other = sites.into_iter().find(|other| *other != site);
    let health = Health::new(clock.clone());
    health.serve(config.health)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let (handle, runner) = start(config.node, clock.clone()).await?;
        let follower = Follower {
            handle: handle.clone(),
            versions,
            database: config.database,
            site,
            other,
            trial: config.trial,
            clock,
        };
        let _api = Api::start(handle.clone(), api)?;
        health.watchdog()?;
        tokio::select! {
            () = runner.run() => {}
            () = look(&handle, &health) => {}
            () = follower.run() => {}
        }
        Err("the node has stopped".into())
    })
}

/// Asks the core again and again how it is. A node that hangs does not answer.
async fn look(handle: &NodeHandle, health: &Health) {
    while let Ok(ready) = handle.ask(|core, now| core.serves(now.uptime)).await {
        health.turned(ready);
        tokio::time::sleep(LOOK_EVERY).await;
    }
}
