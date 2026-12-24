//! The field processor agent's program. Its first argument, or `CAUDALIS_CONFIG`, names the
//! configuration file, which `deploy/config/fp-agent.conf` explains.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use caudalis_fp_agent::host::{FieldHandle, start};
use caudalis_fp_agent::{Detectors, Reading, RemoteSigns, cabinet_users, read_config};
use caudalis_host::{Clock, Health, SystemClock, run_program, start_logging};
use caudalis_proto::DeviceId;
use tracing::warn;

const LOOK_EVERY: Duration = Duration::from_secs(1);

/// The contract of drivers has no detectors yet (spec 009).
struct NoDetectors;

impl Detectors for NoDetectors {
    fn read(&mut self, _: &DeviceId) -> Option<Reading> {
        None
    }
}

fn main() -> ExitCode {
    run_program(run, |config| {
        Ok(cabinet_users(&read_config(config)?.drivers))
    })
}

fn run(config: &str) -> Result<(), Box<dyn std::error::Error>> {
    let config = read_config(config)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone());
    if config.field.tls.is_none() {
        warn!("no TLS: anybody on the way can change the signs. For tests only");
    }
    let health = Health::new(clock.clone());
    health.serve(config.health)?;
    let signs = RemoteSigns::start(config.drivers, clock.clone())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (handle, runner) = start(config.field, signs, Box::new(NoDetectors), clock)?;
    health.watchdog()?;
    runtime.block_on(async {
        tokio::select! {
            () = runner.run() => {}
            () = look(&handle, &health) => {}
        }
    });
    Err("the agent has stopped".into())
}

/// Asks the agent again and again how it is. An agent that hangs does not answer.
async fn look(handle: &FieldHandle<RemoteSigns>, health: &Health) {
    while let Ok(sites) = handle.ask(|agent, _| agent.sites_connected()).await {
        health.turned(sites > 0);
        tokio::time::sleep(LOOK_EVERY).await;
    }
}
