//! The field processor agent's program. Its first argument, or `CAUDALIS_CONFIG`, names the
//! configuration file, which `deploy/config/fp-agent.conf` explains.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use caudalis_fp_agent::cabinet::{self, Asked, Cabinet};
use caudalis_fp_agent::host::{FieldHandle, start};
use caudalis_fp_agent::{Agent, Detectors, Reading, RemoteSigns, cabinet_users, read_config};
use caudalis_host::{Clock, Health, SystemClock, run_program, start_logging};
use caudalis_proto::DeviceId;
use tracing::{error, warn};

const LOOK_EVERY: Duration = Duration::from_secs(1);

/// The contract of drivers has no detectors yet (spec 009).
struct NoDetectors;

impl Detectors for NoDetectors {
    fn read(&mut self, _: &DeviceId) -> Option<Reading> {
        None
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    if let Some(asked) = cabinet::command(&words) {
        let done = asked.map_err(Into::into);
        let done = done.and_then(|(file, asked)| at_the_cabinet(&file, asked));
        let (told, code) = match done {
            Ok(text) => (write!(std::io::stdout(), "{text}"), ExitCode::SUCCESS),
            Err(error) => (
                writeln!(std::io::stderr(), "error: {error}"),
                ExitCode::FAILURE,
            ),
        };
        return told.map_or(ExitCode::FAILURE, |()| code);
    }
    run_program(run, |config| {
        Ok(cabinet_users(&read_config(config)?.drivers))
    })
}

/// What a technician typed.
fn at_the_cabinet(file: &str, asked: Asked) -> Result<String, Box<dyn std::error::Error>> {
    let config = std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
    let program = read_config(&config)?;
    // With `sudo` it is the person, and not root.
    let person = ["SUDO_USER", "USER"]
        .iter()
        .find_map(|name| std::env::var(name).ok());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let person = person.unwrap_or_default();
    Ok(runtime.block_on(cabinet::ask(&program, person, asked))?)
}

fn run(config: &str) -> Result<(), Box<dyn std::error::Error>> {
    let config = read_config(config)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone(), format!("field-{}", config.field.agent.id));
    // A mistake in the files is told now, and not only when there is a bus.
    for tls in [&config.field.tls, &config.drivers.tls] {
        match tls {
            Some(tls) => _ = tls.client()?,
            None => warn!("no TLS: anybody on the way can change the signs. For tests only"),
        }
    }
    if !config.field.stations.is_empty() {
        warn!("no driver can read detectors yet, so nothing is reported of the stations");
    }
    let directory = config.field.state.parent().unwrap_or(Path::new("."));
    if !directory.as_os_str().is_empty() && !directory.is_dir() {
        return Err(format!("state: there is no directory {}", directory.display()).into());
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
        let at_the_cabinet = async {
            match Cabinet::open(&config.cabinet) {
                Ok(cabinet) => cabinet.run(&handle).await,
                // The signs matter more.
                Err(error) => {
                    let socket = config.cabinet.display();
                    error!(%error, %socket, "nobody at the cabinet can take a sign over");
                    std::future::pending().await
                }
            }
        };
        tokio::select! {
            () = runner.run() => {}
            () = look(&handle, &health) => {}
            () = at_the_cabinet => {}
        }
    });
    Err("the agent has stopped".into())
}

/// Asks the agent again and again how it is. An agent that hangs does not answer.
async fn look(handle: &FieldHandle<RemoteSigns>, health: &Health) {
    // It refuses every command while it cannot save.
    let ready = |agent: &mut Agent<_, _>, _| agent.sites_connected() > 0 && !agent.unsaved();
    while let Ok(ready) = handle.ask(ready).await {
        health.turned(ready);
        tokio::time::sleep(LOOK_EVERY).await;
    }
}
