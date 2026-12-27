//! Runs the driver for units of road loops. Its settings come from the environment:
//!
//! - `CAUDALIS_DRIVER`: its name in the configuration of the field processor agent.
//! - `CAUDALIS_BUS`: the bus server of the cabinet, as `host:port`.
//! - `CAUDALIS_UNITS`: the file with the units and their stations.
//! - `CAUDALIS_TLS_AUTHORITIES`, `CAUDALIS_TLS_CERTIFICATE`, `CAUDALIS_TLS_KEY`: the files that say
//!   who the driver is. For tests, `CAUDALIS_NO_TLS=1` instead, at a bus that takes anybody.

use std::sync::Arc;

use caudalis_host::{Clock, SystemClock, Tls, check_server, start_logging, token};
use caudalis_road_loops::{DriverConfig, read_config, run};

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
    let file = setting("CAUDALIS_UNITS")?;
    let text = std::fs::read_to_string(&file).map_err(|error| format!("{file}: {error}"))?;
    let units = read_config(&text).map_err(|error| format!("{file}: {error}"))?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone(), format!("driver-{}", config.name));
    run(config, clock, units).await;
    Ok(())
}
