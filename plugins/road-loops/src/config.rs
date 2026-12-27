use std::collections::BTreeSet;
use std::net::SocketAddr;

use caudalis_host::{BadSettings, read_settings, token};

/// One unit, which has the loops of one station.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitConfig {
    /// Where it listens.
    pub address: SocketAddr,
    /// The station, as in the configuration of the field processor agent.
    pub station: String,
    /// How many lanes it measures.
    pub lanes: u32,
}

/// Reads the file that names the units. `deploy/config/road-loops.conf` explains it.
pub fn read_config(text: &str) -> Result<Vec<UnitConfig>, BadSettings> {
    let mut units = Vec::new();
    let (mut stations, mut addresses) = (BTreeSet::new(), BTreeSet::new());
    for line in read_settings(text)? {
        if line.key() != "unit" {
            return Err(line.wrong("no such setting"));
        }
        let [address, station, lanes] = line.exactly()?;
        let unit = UnitConfig {
            address: line.parse(address)?,
            station: token(station)
                .map_err(|error| line.wrong(error))?
                .to_owned(),
            lanes: line.parse(lanes)?,
        };
        if !(1..=16).contains(&unit.lanes) {
            return Err(line.wrong("a unit has 1 to 16 lanes"));
        }
        if !stations.insert(unit.station.clone()) || !addresses.insert(unit.address) {
            return Err(line.wrong("this station or this unit is there already"));
        }
        units.push(unit);
    }
    if units.is_empty() {
        return Err(BadSettings {
            line: 0,
            problem: "a unit is missing".to_owned(),
        });
    }
    Ok(units)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_example() {
        let units = read_config(include_str!("../../../deploy/config/road-loops.conf")).unwrap();
        let stations: Vec<_> = units
            .iter()
            .map(|u| (u.station.as_str(), u.lanes))
            .collect();
        assert_eq!(stations, [("det1", 2), ("det2", 2)]);
    }

    #[test]
    fn reads_units_and_says_what_is_wrong() {
        let units = read_config("unit 10.0.0.1:4100 d1 3\nunit 10.0.0.2:4100 d2 2\n").unwrap();
        assert_eq!((units.len(), units[1].lanes), (2, 2));
        for (text, problem) in [
            ("", "missing"),
            ("unit 10.0.0.1:1 d1 0", "1 to 16"),
            ("unit 10.0.0.1:1 d1 1\nunit 10.0.0.2:1 d1 1", "already"),
            ("unit 10.0.0.1:1 d1 1\nunit 10.0.0.1:1 d2 1", "already"),
            ("loop 1", "no such"),
        ] {
            let error = read_config(text).unwrap_err().to_string();
            assert!(error.contains(problem), "{text}: {error}");
        }
    }
}
