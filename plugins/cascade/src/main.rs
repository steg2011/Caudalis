//! Runs the integration that reads incident detection cameras. Its settings come from the environment:
//!
//! - `CAUDALIS_PLUGIN`: its name in the configuration of the nodes.
//! - `CAUDALIS_BUS`: the bus servers of the nodes, as `host:port`, with a comma between two.
//! - `CAUDALIS_CAMERAS`: the file with the camera server and its cameras.
//! - `CAUDALIS_TLS_AUTHORITIES`, `CAUDALIS_TLS_CERTIFICATE`, `CAUDALIS_TLS_KEY`: the files that say
//!   who this is. For tests, `CAUDALIS_NO_TLS=1` instead, at a bus that takes anybody.

use std::sync::Arc;
use std::time::Duration;

use caudalis_cascade::{Cameras, Security, read_config};
use caudalis_host::{
    Clock, Link, LinkConfig, SystemClock, Tls, check_server, start_logging, subject, token,
};
use caudalis_proto::Message;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use tracing::warn;

const TELL_EVERY: Duration = Duration::from_secs(1);

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let setting = |name| std::env::var(name).map_err(|error| format!("{name}: {error}"));
    let name = token(&setting("CAUDALIS_PLUGIN")?)?.to_owned();
    let tls = Tls::from_environment()?;
    // A mistake in the files is told now, and not only when there is a bus.
    tls.as_ref().map(Tls::client).transpose()?;
    let servers = setting("CAUDALIS_BUS")?;
    let servers: Vec<_> = servers.split(',').map(str::trim).collect();
    for server in &servers {
        check_server(server)?;
    }
    let file = setting("CAUDALIS_CAMERAS")?;
    let text = std::fs::read_to_string(&file).map_err(|error| format!("{file}: {error}"))?;
    let config = read_config(&text).map_err(|error| format!("{file}: {error}"))?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone(), format!("plugin-{name}"));
    if config.security == Security::None {
        warn!("no security: anybody on the way can say what the cameras see. For tests only");
    }
    // Nobody says anything to this integration.
    let (sender, _inbox) = mpsc::channel(1);
    let links = servers.into_iter().zip(0..).map(|(server, id)| {
        let link = LinkConfig {
            id,
            server: server.to_owned(),
            name: format!("plugin {name}"),
            subjects: Vec::new(),
            tls: tls.clone(),
        };
        Link::open(link, clock.clone(), sender.clone())
    });
    let links: Vec<_> = links.collect();
    let cameras = Cameras::new(config);
    let tell = async {
        let mut tick = tokio::time::interval(TELL_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let seen = cameras.seen().encode_to_vec();
            for link in &links {
                link.send(subject::plugin_seen(&name), seen.clone());
            }
        }
    };
    tokio::join!(cameras.watch(), tell);
    Ok(())
}
