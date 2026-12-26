//! The program that looks after a field processor as a machine (ADR 0021). Its first argument, or
//! `CAUDALIS_CONFIG`, names the configuration file, which `deploy/config/fp-manager.conf` explains.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use caudalis_fp_manager::{Linux, Manager, Program, Sites, read_config};
use caudalis_host::{
    Certificates, Clock, Health, Metrics, SystemClock, random, run_program, start_logging,
};
use caudalis_proto::manage::MachineReport;
use tokio::sync::mpsc;
use tracing::{info, warn};

const TICK: Duration = Duration::from_millis(500);
/// How long an answer has to leave before the program ends.
const LEAVE: Duration = Duration::from_secs(1);

fn main() -> ExitCode {
    run_program(
        run,
        |_| Err("a manager has no bus server of its own".into()),
    )
}

fn run(config: &str) -> Result<(), Box<dyn std::error::Error>> {
    let program = read_config(config, |path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    })?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone(), format!("manager-{}", program.field));
    match &program.tls {
        Some(tls) => _ = tls.client()?,
        None => warn!("no TLS: anybody on the way can restart this machine. For tests only"),
    }
    if !program.state.is_dir() {
        return Err(format!("state: there is no directory {}", program.state.display()).into());
    }
    let health = Health::new(clock.clone());
    health.serve(program.health)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    health.watchdog()?;
    runtime.block_on(manage(program, clock, &health));
    // systemd starts it again.
    Ok(())
}

async fn manage(program: Program, clock: Arc<dyn Clock>, health: &Health) {
    // Not all field processors at the same moment, when they come back together.
    tokio::time::sleep(Duration::from_millis(random() % 2_000)).await;
    let Program {
        field,
        sites,
        tls,
        state,
        listed,
        units,
        ..
    } = program;
    let mut certificates = Certificates::new(tls.iter().map(|tls| tls.certificate.clone()));
    let machine = Linux::new(clock.clone(), state, units);
    let (inbox, mut messages) = mpsc::channel(64);
    let mut sites = Sites::open(field.clone(), &sites, tls, clock.clone(), inbox);
    let mut manager = Manager::new(field, listed, machine);
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last = MachineReport::default();
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Some(report) = manager.on_tick(clock.now()) {
                    sites.report(&report);
                    last = report;
                }
                let mut page = page(&last, &sites);
                certificates.look(clock.now(), &mut page);
                health.publish(page);
                health.turned(sites.up().any(|(_, up)| up));
            }
            Some(message) = messages.recv() => {
                if let Some(order) = sites.on_message(message)
                    && let Some(answer) = manager.on_order(clock.now(), &order)
                {
                    let (id, operator, problem) = (&order.order_id, &order.operator, &answer.problem);
                    info!(id, operator, what = ?order.what, problem, "order");
                    sites.answer(&answer);
                }
                if manager.machine().ends() {
                    info!("starts again");
                    tokio::time::sleep(LEAVE).await;
                    return;
                }
            }
        }
    }
}

fn page(report: &MachineReport, sites: &Sites) -> Metrics {
    let mut page = Metrics::default();
    let mut up = page.gauge(
        "caudalis_site_connected",
        "Whether a node of a site answers this field processor.",
    );
    for (site, connected) in sites.up() {
        up.yes(&[("site", site.as_str())], connected);
    }
    let mut on = page.gauge(
        "caudalis_service_enabled",
        "Whether a service is switched on.",
    );
    for service in &report.services {
        on.yes(&[("service", &service.name)], service.enabled);
    }
    page
}
