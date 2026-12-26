//! Runs the driver for signs with the RTA protocol. Its settings come from the environment:
//!
//! - `CAUDALIS_DRIVER`: its name in the configuration of the field processor agent.
//! - `CAUDALIS_BUS`: the bus server of the cabinet, as `host:port`.
//! - `CAUDALIS_CONTROLLERS`: the file with the controllers and their signs. It holds secrets.
//! - `CAUDALIS_TLS_AUTHORITIES`, `CAUDALIS_TLS_CERTIFICATE`, `CAUDALIS_TLS_KEY`: the files that say
//!   who the driver is. For tests, `CAUDALIS_NO_TLS=1` instead, at a bus that takes anybody.

use std::sync::Arc;

use caudalis_host::{Clock, SystemClock, Tls, check_server, token};
use caudalis_plugin_sdk::{Controllers, DriverConfig, run_driver};
use caudalis_rta_sign::{Station, TcpLine, read_config};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let setting = |name| std::env::var(name).map_err(|error| format!("{name}: {error}"));
    let config = DriverConfig {
        name: token(&setting("CAUDALIS_DRIVER")?)?.to_owned(),
        server: setting("CAUDALIS_BUS")?,
        tls: Tls::from_environment()?,
    };
    check_server(&config.server)?;
    // A mistake in the files is told now, and not only when there is a bus.
    config.tls.as_ref().map(Tls::client).transpose()?;
    let file = setting("CAUDALIS_CONTROLLERS")?;
    let text = std::fs::read_to_string(&file).map_err(|error| format!("{file}: {error}"))?;
    let controllers = read_config(&text).map_err(|error| format!("{file}: {error}"))?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    let stations = controllers.into_iter();
    let stations =
        stations.map(|(at, config)| Station::new(config, TcpLine::new(at), clock.clone()));
    let signs = Controllers::start(stations.collect(), clock.clone())?;
    run_driver(config, clock, signs).await;
    Ok(())
}
