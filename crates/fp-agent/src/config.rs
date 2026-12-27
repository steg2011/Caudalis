use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use caudalis_host::{BadSettings, Line, Once, Tls, check_server, read_settings, token};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{DeviceId, SiteId};

use crate::host::FieldConfig;
use crate::{
    ALGORITHM_HOLD, AgentConfig, CLAIM_HOLD, DeviceConfig, DeviceKind, DriversConfig, MOST_DEVICES,
    StationConfig,
};

const NONE: Duration = Duration::ZERO;
const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
/// PROVISIONAL (spec 015, A5). No document says how long.
const BUFFER: Duration = Duration::from_secs(3_600);
/// How long a field processor may take to find a site after a restart.
const RECONNECT: Duration = Duration::from_secs(10);

/// Everything in the configuration file of the agent's program.
#[derive(Clone, Debug)]
pub struct Program {
    /// Settings of the agent and its connections.
    pub field: FieldConfig,
    /// Its drivers.
    pub drivers: DriversConfig,
    /// Where to answer who asks whether the program is well.
    pub health: SocketAddr,
    /// The socket for somebody at the cabinet.
    pub cabinet: PathBuf,
}

/// Reads the configuration file. `deploy/config/fp-agent.conf` explains each line.
pub fn read_config(text: &str) -> Result<Program, BadSettings> {
    let mut once = Once::default();
    let mut id = "".into();
    let mut state = PathBuf::new();
    let mut health = SocketAddr::from(([127, 0, 0, 1], 8_082));
    let mut cabinet = PathBuf::from("/run/caudalis-fp-agent/cabinet");
    let mut sites: BTreeMap<SiteId, Vec<String>> = BTreeMap::new();
    let mut all_servers = BTreeSet::new();
    let mut devices = BTreeMap::new();
    let mut stations = BTreeSet::new();
    let mut drivers = DriversConfig::default();
    let mut driven = BTreeSet::new();
    let mut tls = None;
    let mut buffer = BUFFER;
    let mut agent = AgentConfig {
        id: "".into(),
        devices: BTreeMap::new(),
        expiry_tolerance: Duration::ZERO,
        algorithm_timeout: ALGORITHM_HOLD,
        claim_hold: CLAIM_HOLD,
        snapshot_every: Duration::from_secs(5),
        shared: BTreeSet::new(),
        most: MOST_DEVICES,
    };
    for line in read_settings(text)? {
        if !matches!(
            line.key(),
            "site" | "device" | "station" | "driver" | "shared"
        ) {
            once.check(&line)?;
        }
        match line.key() {
            "field-processor" => id = identifier(&line, line.exactly::<1>()?[0])?.into(),
            "state" => state = line.path()?,
            "health" => health = line.address()?,
            "cabinet-socket" => cabinet = line.path()?,
            "buffer" => buffer = line.time_within(RECONNECT, 1_440 * MINUTE)?,
            "tls" => tls = Some(Tls::from_line(&line)?),
            "cabinet-tls" => drivers.tls = Some(Tls::from_line(&line)?),
            "no-tls" => line.exactly::<0>().map(|_| ())?,
            // More would let through what the expiry is there to stop (INV-07).
            "expiry-tolerance" => agent.expiry_tolerance = line.time_within(NONE, 5 * SECOND)?,
            // Less would clear them at every restart, before a site can be reached (INV-15).
            "algorithm-timeout" => {
                agent.algorithm_timeout = line.time_within(RECONNECT, 1_440 * MINUTE)?;
            }
            "claim-hold" => agent.claim_hold = line.time_within(RECONNECT, 1_440 * MINUTE)?,
            // A site takes a field processor for silent after 12 s.
            "snapshot-every" => agent.snapshot_every = line.time_within(SECOND, 10 * SECOND)?,
            "site" => {
                let ([site], servers) = line.first()?;
                let servers: Vec<String> = servers.to_vec();
                if servers.is_empty() {
                    return Err(line.wrong("a site needs a bus server"));
                }
                for server in &servers {
                    check_server(server).map_err(|error| line.wrong(error))?;
                    // Two sites that are one would hide that there is no redundancy (INV-08).
                    if !all_servers.insert(server.clone()) {
                        return Err(line.wrong(format!("{server} is there already")));
                    }
                }
                if sites.insert(site.into(), servers).is_some() {
                    return Err(line.wrong("this site is there already"));
                }
            }
            "device" => {
                let (device, config) = device(&line)?;
                if devices.insert(device, config).is_some() {
                    return Err(line.wrong("this device is there already"));
                }
            }
            "station" => {
                let ([station], reader) = line.first()?;
                let station = DeviceId::new(identifier(&line, station)?);
                match reader {
                    [] => {}
                    [driver, lanes] => {
                        let driver = identifier(&line, driver)?.to_owned();
                        let lanes = lanes.parse().ok().filter(|lanes| (1..=16).contains(lanes));
                        let lanes =
                            lanes.ok_or_else(|| line.wrong("a station has 1 to 16 lanes"))?;
                        let read = StationConfig { driver, lanes };
                        drivers.stations.insert(station.clone(), read);
                    }
                    _ => return Err(line.wrong("a station has a driver and a number of lanes")),
                }
                if !stations.insert(station) {
                    return Err(line.wrong("this station is there already"));
                }
            }
            "shared" => {
                let ([first], more) = line.first()?;
                for sign in [first].into_iter().chain(more.iter().map(String::as_str)) {
                    if !agent.shared.insert(DeviceId::new(sign)) {
                        return Err(line.wrong(format!("{sign} is shared already")));
                    }
                }
            }
            "most-devices" => {
                let [most] = line.exactly()?;
                let most = most.parse().ok().filter(|most| (1..=1_000).contains(most));
                agent.most = most.ok_or_else(|| line.wrong("a number from 1 to 1000"))?;
            }
            "cabinet-bus" => {
                let [server] = line.exactly()?;
                check_server(server).map_err(|error| line.wrong(error))?;
                drivers.server = server.to_owned();
            }
            "driver" => {
                let ([name], signs) = line.first()?;
                let signs: BTreeSet<DeviceId> = signs.iter().map(DeviceId::new).collect();
                if let Some(sign) = signs.iter().find(|sign| !driven.insert((*sign).clone())) {
                    return Err(line.wrong(format!("{sign} has a driver already")));
                }
                let name = identifier(&line, name)?.to_owned();
                if drivers.drivers.insert(name, signs).is_some() {
                    return Err(line.wrong("this driver is there already"));
                }
            }
            _ => return Err(line.wrong("there is no such setting")),
        }
    }
    once.need(&["field-processor", "state", "cabinet-bus"])?;
    let whole = |problem: String| BadSettings { line: 0, problem };
    if sites.is_empty() {
        return Err(whole("there is no site".into()));
    }
    // Nobody should go without by mistake.
    let without = once.has("no-tls");
    if without == tls.is_some() || without == drivers.tls.is_some() {
        return Err(whole(
            "needs both tls and cabinet-tls, or only no-tls".into(),
        ));
    }
    // One without a driver could never show anything, and one without settings never would.
    let alone = |sign: &&DeviceId| devices.contains_key(*sign) != driven.contains(*sign);
    if let Some(sign) = devices.keys().chain(&driven).find(alone) {
        return Err(whole(format!(
            "{sign} needs both a device line and a driver"
        )));
    }
    if let Some(both) = stations.iter().find(|id| devices.contains_key(*id)) {
        return Err(whole(format!("{both} is both a sign and a station")));
    }
    if let Some(sign) = agent.shared.iter().find(|id| !devices.contains_key(*id)) {
        return Err(whole(format!("{sign} is shared and has no device line")));
    }
    let mut readers = drivers.stations.values().map(|station| &station.driver);
    if let Some(driver) = readers.find(|driver| drivers.drivers.contains_key(*driver)) {
        return Err(whole(format!(
            "{driver} has signs, so it cannot read detectors"
        )));
    }
    // The right to a shared sign runs out after 75 s. It has to be blank by then (ADR 0022).
    let longest = agent.claim_hold.max(agent.algorithm_timeout);
    if !agent.shared.is_empty() && longest > MINUTE {
        return Err(whole(
            "with shared signs, claim-hold and algorithm-timeout must not be over 60 s".into(),
        ));
    }
    drivers.shared.clone_from(&agent.shared);
    agent.id = id;
    agent.devices = devices;
    Ok(Program {
        field: FieldConfig {
            agent,
            stations,
            sites,
            tls,
            state,
            buffer,
        },
        drivers,
        health,
        cabinet,
    })
}

fn identifier<'a>(line: &Line, word: &'a str) -> Result<&'a str, BadSettings> {
    token(word).map_err(|error| line.wrong(error))
}

/// `device ID KIND DEFAULT [FALLBACK]`
fn device(line: &Line) -> Result<(DeviceId, DeviceConfig), BadSettings> {
    let ([id, kind, default], rest) = line.first()?;
    let kind = match kind {
        "speed" => DeviceKind::Speed,
        "lane" => DeviceKind::Lane,
        "message" => DeviceKind::Message,
        _ => return Err(line.wrong("a device is a speed, lane or message sign")),
    };
    let fallback = match rest {
        [] => None,
        [word] => Some(kind.value(word).map_err(|error| line.wrong(error))?),
        _ => return Err(line.wrong("too many words")),
    };
    let config = DeviceConfig {
        kind,
        default: kind.value(default).map_err(|error| line.wrong(error))?,
        fallback,
    };
    Ok((identifier(line, id)?.into(), config))
}

impl DeviceKind {
    /// Reads a value as people write it. The error is for them.
    pub fn value(self, word: &str) -> Result<OutputValue, String> {
        let value = match self {
            Self::Speed => {
                let kmh = word.parse();
                Value::SpeedKmh(kmh.map_err(|_| format!("{word:?} is not a speed in km/h"))?)
            }
            Self::Message => Value::Text(word.to_owned()),
            Self::Lane => match word {
                "open" => Value::Lane(LaneState::Open.into()),
                "merge-left" => Value::Lane(LaneState::MergeLeft.into()),
                "merge-right" => Value::Lane(LaneState::MergeRight.into()),
                "closed" => Value::Lane(LaneState::Closed.into()),
                _ => Value::SpeedKmh(word.parse().map_err(
                    |_| "a lane is open, merge-left, merge-right or closed, or has a speed in km/h",
                )?),
            },
        };
        Ok(value.into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/config/fp-agent.conf");

    /// Spec 020, AC1.
    #[test]
    fn the_timers_are_those_of_adr_0016() {
        let agent = read_config(EXAMPLE).unwrap().field.agent;
        let minute = Duration::from_secs(60);
        assert_eq!(
            (agent.claim_hold, agent.algorithm_timeout),
            (minute, minute)
        );
        assert!(EXAMPLE.contains("\n#algorithm-timeout 60s\n#claim-hold 60s\n"));
    }

    /// AC1.
    #[test]
    fn the_example_is_read() {
        let program = read_config(EXAMPLE).unwrap();
        assert_eq!(program.field.agent.id, "fp1".into());
        assert_eq!(program.field.sites.len(), 2);
        let sign = &program.field.agent.devices["speed1"];
        assert_eq!(sign.default, Value::SpeedKmh(100).into());
        assert_eq!(sign.fallback, Some(Value::SpeedKmh(80).into()));
        let signs: usize = program.drivers.drivers.values().map(BTreeSet::len).sum();
        assert_eq!(signs, program.field.agent.devices.len());
    }

    fn good_text(tls: &str) -> String {
        format!("field-processor f\nstate s\ncabinet-bus c:1\n{tls}\nsite a x:1\n")
    }

    /// AC1: the program does not start with a file that somebody got wrong.
    #[test]
    fn mistakes_are_refused() {
        let good = good_text("no-tls");
        assert!(read_config(&good).is_ok());
        for (added, problem) in [
            ("speed 5", "line 6: speed: there is no such setting"),
            ("state t", "line 6: state: may be given only once"),
            ("site a y:1", "this site is there already"),
            ("site b", "needs a bus server"),
            ("site b x:port", "x:port"),
            ("device s speed fast\ndriver d s", "fast"),
            ("device s door open\ndriver d s", "speed, lane or message"),
            ("device l lane shut\ndriver d l", "a lane is"),
            ("device s speed 100 80 60\ndriver d s", "too many"),
            ("device s speed 100", "s needs both"),
            ("driver d s", "s needs both"),
            (
                "device s speed 100\ndriver d s\ndriver e s",
                "driver already",
            ),
            ("device s.t speed 100\ndriver d s.t", "s.t"),
            ("device s speed 100\ndriver d s\nstation s", "both a sign"),
            ("claim-hold 60", "a time looks like"),
            ("tls a c k", "or only no-tls"),
            ("cabinet-tls a c k", "or only no-tls"),
            ("claim-hold 9s", "from 10s"),
            ("algorithm-timeout 0s", "from 10s"),
            ("expiry-tolerance 6s", "from 0ns to 5s"),
            ("snapshot-every 0s", "from 1s to 10s"),
            ("buffer 1441min", "from 10s"),
            ("site b x:1", "x:1 is there already"),
            ("site b y:1 y:1", "y:1 is there already"),
            ("shared s", "s is shared and has no device line"),
            (
                "device s speed 100\ndriver d s\nshared s s",
                "s is shared already",
            ),
            (
                "device s speed 100\ndriver d s\nshared s\nclaim-hold 61s",
                "must not be over 60 s",
            ),
            ("most-devices 0", "most-devices"),
            ("most-devices 1001", "most-devices"),
        ] {
            let error = read_config(&format!("{good}{added}")).unwrap_err();
            assert!(error.to_string().contains(problem), "{added}: {error}");
        }
        for (instead, good) in [
            ("", false),
            ("tls a c k", false),
            ("cabinet-tls a c k", false),
            ("tls a c k\ncabinet-tls a c k", true),
        ] {
            let result = read_config(&good_text(instead));
            assert_eq!(result.is_ok(), good, "{instead}: {result:?}");
        }
        assert!(read_config("").is_err());
        let error = read_config(good.trim_end().trim_end_matches("site a x:1")).unwrap_err();
        assert!(error.to_string().contains("no site"), "{error}");
    }

    /// Spec 042, A1.
    #[test]
    fn devices_are_shared_only_if_the_file_says_so() {
        let good = good_text("no-tls");
        let agent = read_config(&good).unwrap().field.agent;
        assert!(agent.shared.is_empty());
        assert_eq!(agent.most, crate::MOST_DEVICES);
        let shared =
            "device s speed 100\ndevice t speed 100\ndriver d s t\nshared t\nmost-devices 8";
        let agent = read_config(&format!("{good}{shared}")).unwrap().field.agent;
        assert_eq!((agent.shared, agent.most), (["t".into()].into(), 8));
    }

    proptest! {
        #[test]
        fn no_file_makes_it_panic(
            lines in proptest::collection::vec(
                "(field-processor|state|site|device|driver|station|shared|most-devices|claim-hold|health|cabinet-bus|tls|no-tls)\
                 ( [a-z0-9:.]{0,6}| speed| lane| open| 5s| \"\")*",
                0..12,
            )
        ) {
            let _ = read_config(&lines.join("\n"));
        }
    }
}
