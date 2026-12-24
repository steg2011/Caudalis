//! Runs the sample driver. Its settings come from the environment:
//!
//! - `CAUDALIS_DRIVER`: its name in the configuration of the field processor agent.
//! - `CAUDALIS_BUS`: the bus server of the cabinet, as `host:port`.
//! - `CAUDALIS_DEVICES`: its devices, separated by commas.
//! - `CAUDALIS_SIGNS`: the directory with the invented signs.
//! - `CAUDALIS_TLS_AUTHORITIES`, `CAUDALIS_TLS_CERTIFICATE`, `CAUDALIS_TLS_KEY`: the files that say
//!   who the driver is. For tests, `CAUDALIS_NO_TLS=1` instead, at a bus that takes anybody.

use std::sync::Arc;

use caudalis_host::{SystemClock, Tls, check_server, token};
use caudalis_plugin_sdk::{DriverConfig, run_driver};
use caudalis_proto::DeviceId;
use caudalis_sample_sign::FileSigns;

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
    let devices = setting("CAUDALIS_DEVICES")?;
    let devices = devices.split(',').map(|id| token(id).map(DeviceId::new));
    let signs = FileSigns {
        directory: setting("CAUDALIS_SIGNS")?.into(),
        devices: devices.collect::<Result<_, _>>()?,
    };
    run_driver(config, Arc::new(SystemClock::new()?), signs).await;
    Ok(())
}
