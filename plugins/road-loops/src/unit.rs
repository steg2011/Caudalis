use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, Link, LinkConfig, Tls, subject};
use caudalis_proto::Message;
use caudalis_proto::plugin::Measured;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tracing::{info, warn};

use crate::{Reader, UnitConfig};

const CONNECT_WITHIN: Duration = Duration::from_secs(3);
const AGAIN_AFTER: Duration = Duration::from_secs(2);
/// A unit says something each second. After this long without a word the connection is given up.
const SILENT_AFTER: Duration = Duration::from_secs(5);
const PIECE: usize = 1_024;

/// Where the driver finds the bus of its cabinet.
#[derive(Clone, Debug)]
pub struct DriverConfig {
    /// Its name in the configuration of the field processor agent.
    pub name: String,
    /// The bus server of the cabinet, as `host:port`.
    pub server: String,
    /// How to prove that this is the driver. `None` only in a lab.
    pub tls: Option<Tls>,
}

/// Reads all units and tells the field processor what they count. Runs for ever.
pub async fn run(config: DriverConfig, clock: Arc<dyn Clock>, units: Vec<UnitConfig>) {
    // Nobody says anything to this driver.
    let (sender, _inbox) = mpsc::channel(1);
    let link = LinkConfig {
        id: 0,
        server: config.server,
        name: format!("driver {}", config.name),
        subjects: Vec::new(),
        tls: config.tls,
    };
    let link = Arc::new(Link::open(link, clock, sender));
    info!(driver = config.name, units = units.len(), "driver started");
    let mut tasks = JoinSet::new();
    for unit in units {
        let (link, subject) = (link.clone(), subject::measured(&config.name));
        tasks.spawn(async move {
            loop {
                let why = read(&unit, |measured| {
                    link.send(subject.clone(), measured.encode_to_vec());
                });
                let why = why.await;
                warn!(station = unit.station, why, "the unit is not read");
                sleep(AGAIN_AFTER).await;
            }
        });
    }
    while tasks.join_next().await.is_some() {}
}

/// Reads one unit until the connection ends, and says why it did.
async fn read(unit: &UnitConfig, tell: impl Fn(Measured)) -> String {
    let stream = match timeout(CONNECT_WITHIN, TcpStream::connect(unit.address)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => return error.to_string(),
        Err(_) => return "it does not answer".to_owned(),
    };
    let mut stream = stream;
    // After a gap nothing of an old line may be left.
    let mut reader = Reader::new(&unit.station, unit.lanes);
    let mut piece = [0; PIECE];
    info!(station = unit.station, "the unit is read");
    loop {
        let bytes = match timeout(SILENT_AFTER, stream.read(&mut piece)).await {
            Ok(Ok(0)) => return "it has closed the connection".to_owned(),
            Ok(Ok(count)) => piece.get(..count).unwrap_or_default(),
            Ok(Err(error)) => return error.to_string(),
            Err(_) => return "it says nothing any more".to_owned(),
        };
        let lanes = reader.read(bytes);
        if !lanes.is_empty() {
            tell(Measured { lanes });
        }
    }
}
