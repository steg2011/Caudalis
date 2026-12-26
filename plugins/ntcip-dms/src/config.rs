use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::time::Duration;

use caudalis_host::{BadSettings, read_settings, token};
use caudalis_proto::DeviceId;

use crate::face::Kind;
use crate::station::{Memory, SignConfig};

/// For a sign on the network of the cabinet.
const ANSWER_WITHIN: Duration = Duration::from_millis(50);

/// Reads the file that names the signs. `deploy/config/ntcip-dms.conf` explains it.
pub fn read_config(text: &str) -> Result<Vec<(SocketAddr, SignConfig)>, BadSettings> {
    let mut signs: Vec<(SocketAddr, SignConfig)> = Vec::new();
    let mut taken = BTreeSet::new();
    for line in read_settings(text)? {
        if line.key() == "sign" {
            let [device, server, kind, rows, columns] = line.exactly()?;
            let device = DeviceId::new(token(device).map_err(|error| line.wrong(error))?);
            let server: SocketAddr = line.parse(server)?;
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
            // Two that drive one sign would undo each other's work.
            if !taken.insert(device.to_string()) || !taken.insert(server.to_string()) {
                return Err(line.wrong(format!("{device} or {server} is there twice")));
            }
            let config = SignConfig {
                device,
                kind,
                community: String::new(),
                memory: Memory::Volatile,
                messages: 0..=0,
                graphics: 0..=0,
                answer_within: ANSWER_WITHIN,
            };
            signs.push((server, config));
            continue;
        }
        let Some((_, sign)) = signs.last_mut() else {
            return Err(line.wrong("a sign comes first"));
        };
        match line.key() {
            "community" => {
                let [name] = line.exactly()?;
                name.clone_into(&mut sign.community);
            }
            "messages" => {
                let [memory, first, last] = line.exactly()?;
                sign.memory = match memory {
                    "volatile" => Memory::Volatile,
                    "changeable" => Memory::Changeable,
                    _ => return Err(line.wrong("the memory is volatile or changeable")),
                };
                sign.messages = line.parse(first)?..=line.parse(last)?;
            }
            "graphics" => {
                let [first, last] = line.exactly()?;
                sign.graphics = line.parse(first)?..=line.parse(last)?;
            }
            "answer-within" => {
                let (least, most) = (Duration::from_millis(10), Duration::from_millis(150));
                sign.answer_within = line.time_within(least, most)?;
            }
            _ => return Err(line.wrong("no such setting")),
        }
    }
    let wrong = |problem| BadSettings { line: 0, problem };
    if signs.is_empty() {
        return Err(wrong("there is no sign".to_owned()));
    }
    for (_, sign) in &signs {
        if sign.community.is_empty() {
            return Err(wrong(format!("{} has no community", sign.device)));
        }
        sign.check().map_err(wrong)?;
    }
    Ok(signs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/config/ntcip-dms.conf");

    #[test]
    fn the_example_can_be_read() {
        let signs = read_config(EXAMPLE).unwrap();
        let sizes: Vec<_> = signs.iter().map(|(_, sign)| sign.kind.size()).collect();
        assert_eq!(sizes, [Some((48, 48)), Some((48, 48)), None]);
        assert_eq!(signs[1].1.answer_within, Duration::from_millis(40));
        assert_eq!(signs[2].1.memory, Memory::Changeable);
    }

    #[test]
    fn mistakes_are_told() {
        let speed = "sign s1 10.0.0.1:161 speed 48 48\ncommunity c\nmessages volatile 1 14\n";
        let whole = format!("{speed}graphics 1 14\n");
        read_config(&whole).unwrap();
        for (text, problem) in [
            ("", "no sign"),
            ("community c", "a sign comes first"),
            ("sign s1 sign:161 speed 48 48", "invalid"),
            ("sign s1 10.0.0.1:161 clock 48 48", "a sign is"),
            ("sign s1 10.0.0.1:161 speed 48", "5 words"),
            ("sign s1 10.0.0.1:161 speed 48 48", "no community"),
            (speed, "14 graphics, and there are 0"),
            (&format!("{speed}graphics 1 13"), "and there are 13"),
            (&whole.replace("48 48", "20 48"), "need 24 to 255"),
            (&whole.replace("1 14\ng", "1 1\ng"), "two messages"),
            (&whole.replace("volatile", "permanent"), "volatile or"),
            (&format!("{whole}answer-within 5s"), "must be from"),
            (&format!("{whole}colour red"), "no such setting"),
            (&format!("{whole}{}", whole.replace("s1", "s2")), "twice"),
        ] {
            let Err(error) = read_config(text) else {
                panic!("{text:?} passes");
            };
            assert!(error.to_string().contains(problem), "{text:?}: {error}");
        }
    }
}
