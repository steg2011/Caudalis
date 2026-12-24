//! The program of a site node. Its first argument, or `CAUDALIS_CONFIG`, names the
//! configuration file, which `deploy/config/node.conf` explains.

use std::collections::BTreeSet;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use caudalis_api::{Api, ApiConfig, Operators};
use caudalis_db::Database;
use caudalis_host::{Clock, Health, SystemClock, run_program, server_with, start_logging};
use caudalis_node::{NodeHandle, bus_users, check, start};
use caudalis_noded::{AuditFile, Follower, Recorder, Versions, read_config};
use caudalis_proto::api::HistoryStatus;
use caudalis_proto::log::Started;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tracing::{info, warn};

const LOOK_EVERY: Duration = Duration::from_secs(1);

type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    run_program(run, |config| {
        let mut config = read_config(config)?;
        let (versions, loaded) = Versions::look(config.versions, config.road)?;
        config.node.routes = versions.routes(&loaded);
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
    let mut api = ApiConfig {
        listen: config.api,
        tls: config.api_tls,
        operators: read(&config.operators, str::parse::<Operators>)?,
        history: None,
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone(), format!("node-{}", config.node.id));
    match &config.node.tls {
        // A mistake in the files is told now, and not only when there is a bus.
        Some(tls) => _ = tls.client()?,
        None => warn!("no TLS: anybody on the way can take control. For tests only"),
    }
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
    if let Some((certificate, key)) = &api.tls {
        server_with(certificate, key)?;
    }
    // In use already, for instance.
    TcpListener::bind(api.listen).map_err(|error| format!("api {}: {error}", api.listen))?;
    let audit = |(database, file): (Database, PathBuf)| {
        let audit = AuditFile::open(&file).map_err(|e| format!("{}: {e}", file.display()));
        audit.map(|audit| (database, audit))
    };
    let history = config.history.map(audit).transpose()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(check(&config.node))?;
    // Only now, so that no such mistake counts against a version of the road.
    let (dir, file) = (config.versions, config.road);
    let (versions, loaded) = Versions::start(dir.clone(), file.clone())?;
    config.node.road = loaded.road.clone();
    config.node.routes = versions.routes(&loaded);
    let started = Started {
        release: config.node.site.release.clone(),
        lab: config.node.site.lab,
        road_version: loaded.road.version,
    };
    let node = config.node.id.clone();
    runtime.block_on(async {
        let (handle, runner) = start(config.node, clock.clone()).await?;
        if let Some((database, audit)) = history {
            let (status, watched) = watch::channel(HistoryStatus::default());
            api.history = Some(watched);
            let recorder = Recorder {
                handle: handle.clone(),
                node,
                started,
                database,
                audit,
                clock: clock.clone(),
                status,
            };
            recorder.start()?;
        }
        let follower = Follower {
            handle: handle.clone(),
            versions,
            loaded,
            database: config.database,
            site,
            other,
            trial: config.trial,
            clock,
            unknown: None,
        };
        let _api = Api::start(handle.clone(), api)?;
        let mut terminate = signal(SignalKind::terminate())?;
        health.watchdog()?;
        tokio::select! {
            () = runner.run() => {}
            () = look(&handle, &health) => {}
            () = follower.run() => {}
            _ = terminate.recv() => {
                // The follower may have changed it.
                Versions::look(dir, file)?.0.stopped()?;
                info!("told to stop");
                return Ok(());
            }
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
