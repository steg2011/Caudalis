use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use caudalis_host::{Clock, END_OF_TIME, Health, write_atomically};
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use crate::settings::parse;
use crate::{End, Report, Settings, ask};

const EVERY: Duration = Duration::from_secs(1);
/// How many probes to wait until the report is saved again.
const SAVE_AFTER: u32 = 10;

/// Reads the report of an earlier run. A new one if there was none.
fn load(file: &Path) -> Result<Report, String> {
    let name = |error: &dyn std::fmt::Display| format!("{}: {error}", file.display());
    match std::fs::read_to_string(file) {
        Ok(text) => Report::read(&text).map_err(|error| name(&error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Report::default()),
        Err(error) => Err(name(&error)),
    }
}

/// The report of the probe that has these settings, as it was last saved. The token is not
/// needed for that.
pub fn report_of(settings: &str) -> Result<String, String> {
    let (settings, _) = parse(settings).map_err(|error| error.to_string())?;
    let settings = settings("");
    Ok(load(&settings.state)?.text(&settings.site))
}

/// Probes until somebody tells it to stop.
pub async fn run(settings: Settings, clock: Arc<dyn Clock>) -> Result<(), String> {
    let report = load(&settings.state)?;
    // A mistake in the name is told now, and not only in the log.
    save(&settings.state, &report).map_err(|e| format!("{}: {e}", settings.state.display()))?;
    let report = Arc::new(Mutex::new(report));
    let (shown, site) = (report.clone(), settings.site.clone());
    let health = Health::new(clock.clone());
    let health = health.with_page("/availability", move || lock(&shown).text(&site));
    let failed = |what: &'static str| move |error: io::Error| format!("{what}: {error}");
    health.serve(settings.health).map_err(failed("health"))?;
    let mut terminate = signal(SignalKind::terminate()).map_err(failed("signals"))?;
    health.watchdog().map_err(failed("systemd"))?;

    let mut every = tokio::time::interval(EVERY);
    // One that comes late says nothing about the second it was meant for.
    every.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut saving: Option<JoinHandle<bool>> = None;
    let (mut unsaved, mut can_save) = (0, true);
    loop {
        tokio::select! {
            _ = every.tick() => {}
            _ = terminate.recv() => break,
        }
        let sent = clock.now();
        if sent.uptime == END_OF_TIME {
            return Err("the clock has failed".to_owned());
        }
        let outcome = ask(&settings.nodes).await;
        if let Some(interruption) = lock(&report).record(sent, &outcome) {
            let (reason, seconds) = (interruption.trouble, interruption.lasted.as_secs_f64());
            if interruption.end == End::Over {
                info!(seconds, %reason, "the interruption is over");
            } else {
                warn!(%reason, details = outcome.details, "an interruption has begun");
            }
        }
        unsaved += 1;
        // A slow disk must not keep it from measuring.
        if let Some(done) = saving.take_if(|saving| saving.is_finished()) {
            can_save = done.await.unwrap_or(false);
        }
        if unsaved >= SAVE_AFTER && saving.is_none() {
            unsaved = 0;
            saving = Some(save_aside(settings.state.clone(), lock(&report).clone()));
        }
        health.turned(can_save);
    }
    if let Some(saving) = saving {
        let _ = saving.await;
    }
    info!("told to stop");
    let last = save(&settings.state, &lock(&report));
    last.map_err(failed("the report was not saved"))
}

fn lock(report: &Mutex<Report>) -> MutexGuard<'_, Report> {
    report.lock().unwrap_or_else(PoisonError::into_inner)
}

fn save(file: &Path, report: &Report) -> io::Result<()> {
    write_atomically(file, report.write().as_bytes())
}

/// Saves it on another thread. True if that worked.
fn save_aside(file: PathBuf, report: Report) -> JoinHandle<bool> {
    tokio::task::spawn_blocking(move || {
        let saved = save(&file, &report);
        if let Err(error) = &saved {
            warn!(%error, file = %file.display(), "the report is not saved");
        }
        saved.is_ok()
    })
}
