use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::time::Duration;

use caudalis_host::{BadSettings, read_settings, token};
use caudalis_proto::DeviceId;

use crate::face::Kind;
use crate::station::{SignConfig, StationConfig};

/// The timer T0 for a controller on the network of the cabinet.
const ANSWER_WITHIN: Duration = Duration::from_millis(50);

/// Reads the file that names the controllers and their signs. `deploy/config/rta-sign.conf` explains it.
pub fn read_config(text: &str) -> Result<Vec<(SocketAddr, StationConfig)>, BadSettings> {
    let mut stations: Vec<(SocketAddr, StationConfig)> = Vec::new();
    let mut devices = BTreeSet::new();
    for line in read_settings(text)? {
        let hex = |word: &str| {
            let wrong = |_| line.wrong("the address and the offsets are hexadecimal");
            u16::from_str_radix(word, 16).map_err(wrong)
        };
        let byte = |word: &str| {
            let wrong = |_| line.wrong("the address and the seed offset have two digits");
            u8::try_from(hex(word)?).map_err(wrong)
        };
        if line.key() == "controller" {
            let [server, address, seed, password, first, last] = line.exactly()?;
            let config = StationConfig {
                address: byte(address)?,
                seed_offset: byte(seed)?,
                password_offset: hex(password)?,
                frames: line.parse(first)?..=line.parse(last)?,
                answer_within: ANSWER_WITHIN,
                signs: BTreeMap::new(),
            };
            stations.push((line.parse(server)?, config));
            continue;
        }
        let Some((_, station)) = stations.last_mut() else {
            return Err(line.wrong("a controller comes first"));
        };
        match line.key() {
            "answer-within" => {
                let (least, most) = (Duration::from_millis(10), Duration::from_millis(150));
                station.answer_within = line.time_within(least, most)?;
            }
            "sign" => {
                let [device, number, kind, rows, columns] = line.exactly()?;
                let device = DeviceId::new(token(device).map_err(|error| line.wrong(error))?);
                let (rows, columns) = (line.parse(rows)?, line.parse(columns)?);
                let kind = match kind {
                    "speed" => Kind::Speed { rows, columns },
                    "lane" => Kind::Lane { rows, columns },
                    "message" => Kind::Message {
                        lines: rows,
                        columns,
                    },
                    _ => return Err(line.wrong("a sign is a speed, lane or message sign")),
                };
                if !devices.insert(device.clone()) {
                    return Err(line.wrong(format!("{device} is there twice")));
                }
                let number = line.parse(number)?;
                station.signs.insert(device, SignConfig { number, kind });
                station.check().map_err(|problem| line.wrong(problem))?;
            }
            _ => return Err(line.wrong("no such setting")),
        }
    }
    if stations.iter().any(|(_, station)| station.signs.is_empty()) || stations.is_empty() {
        return Err(BadSettings {
            line: 0,
            problem: "a controller with a sign is missing".to_owned(),
        });
    }
    Ok(stations)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/config/rta-sign.conf");

    #[test]
    fn the_example_can_be_read() {
        let stations = read_config(EXAMPLE).unwrap();
        let signs: Vec<_> = stations.iter().map(|(_, s)| s.signs.len()).collect();
        assert_eq!(signs, [1, 3, 1]);
        assert_eq!(stations[0].1.password_offset, 0x5A5A);
    }

    #[test]
    fn mistakes_are_told() {
        let first = "controller 10.0.0.1:4001 02 22 5A5A 1 60\n";
        for (text, problem) in [
            ("", "is missing"),
            (first, "is missing"),
            ("sign s1 1 speed 48 48", "a controller comes first"),
            ("controller 10.0.0.1:4001 102 22 5A5A 1 60", "two digits"),
            ("controller 10.0.0.1:4001 02 22 XYZ 1 60", "hexadecimal"),
            ("controller cabinet:4001 02 22 5A5A 1 60", "invalid"),
            (&format!("{first}sign s1 1 speed 48"), "5 words"),
            (&format!("{first}sign s1 1 clock 48 48"), "a sign is"),
            (&format!("{first}sign s1 0 speed 48 48"), "taken"),
            (&format!("{first}sign s1 1 speed 5 48"), "7 rows"),
            (&format!("{first}sign s1 1 message 20 48"), "255"),
            (
                &format!("{first}sign a 1 speed 9 48\nsign b 1 speed 9 48"),
                "taken",
            ),
            (
                &format!("{first}sign a 1 speed 9 48\nsign a 2 speed 9 48"),
                "twice",
            ),
            (
                "controller 10.0.0.1:4001 02 22 5A5A 1 9\nsign s1 1 speed 48 48",
                "need 16 frames, and there are 9",
            ),
            (&format!("{first}answer-within 5s"), "must be from"),
            (&format!("{first}colour red"), "no such setting"),
        ] {
            let Err(error) = read_config(text) else {
                panic!("{text:?} passes");
            };
            assert!(error.to_string().contains(problem), "{text:?}: {error}");
        }
    }
}
