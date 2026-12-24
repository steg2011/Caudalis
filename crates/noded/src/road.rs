use std::collections::BTreeSet;

use caudalis_control::{Corridor, Gantry, RoadModel};
use caudalis_gateway::Routes;
use caudalis_host::{BadSettings, Line, Once, read_settings, token};
use caudalis_proto::{CorridorId, DeviceId};

/// Reads the road and the wiring of its devices (spec 009, A3).
/// `deploy/config/road.conf` explains each line.
pub fn read_road(text: &str) -> Result<(RoadModel, Routes), BadSettings> {
    let mut once = Once::default();
    let mut road = RoadModel::default();
    let mut routes = Routes::new();
    // Every device on a road, and the line that puts it there.
    let mut placed: Vec<(DeviceId, Line)> = Vec::new();
    for line in read_settings(text)? {
        match line.key() {
            "version" => {
                once.check(&line)?;
                road.version = line.only()?;
            }
            "corridor" => {
                let [id, normal, step, lanes] = line.exactly()?;
                let corridor = Corridor {
                    normal_kmh: at_least_one(&line, normal)?,
                    max_step_kmh: at_least_one(&line, step)?,
                    lanes: line.parse(lanes)?,
                    gantries: Vec::new(),
                    stations: Default::default(),
                };
                let id = identifier(&line, id)?.into();
                if road.corridors.insert(id, corridor).is_some() {
                    return Err(line.wrong("this corridor is there already"));
                }
            }
            "gantry" => {
                let ([id, position], signs) = line.first()?;
                let corridor = corridor(&mut road, &line, id)?;
                let gantry = gantry(&line, position, signs, corridor.lanes)?;
                let signs = gantry.speed.iter().chain(&gantry.message);
                let signs = signs.chain(gantry.lanes.values()).cloned();
                placed.extend(signs.map(|sign| (sign, line.clone())));
                corridor.gantries.push(gantry);
            }
            "station" => {
                let [id, position, station] = line.exactly()?;
                let corridor = corridor(&mut road, &line, id)?;
                let station = DeviceId::new(identifier(&line, station)?);
                corridor
                    .stations
                    .insert(station.clone(), line.parse(position)?);
                placed.push((station, line));
            }
            "canary" => {
                once.check(&line)?;
                let [id] = line.exactly()?;
                let canary = DeviceId::new(identifier(&line, id)?);
                road.canary = Some(canary.clone());
                placed.push((canary, line));
            }
            "field-processor" => {
                let ([field], devices) = line.first()?;
                let field = identifier(&line, field)?;
                for device in devices {
                    if routes
                        .insert(device.as_str().into(), field.into())
                        .is_some()
                    {
                        return Err(line.wrong(format!("{device} is wired already")));
                    }
                }
            }
            _ => return Err(line.wrong("there is no such setting")),
        }
    }
    once.need(&["version"])?;
    let mut seen = BTreeSet::new();
    for (device, line) in &placed {
        if !seen.insert(device) {
            return Err(line.wrong(format!("{device} is somewhere else already")));
        }
        if !routes.contains_key(device) {
            return Err(line.wrong(format!("{device} is not wired to a field processor")));
        }
    }
    if let Some(device) = routes.keys().find(|device| !seen.contains(device)) {
        return Err(BadSettings {
            line: 0,
            problem: format!("{device} is wired, but not on any road"),
        });
    }
    Ok((road, routes))
}

/// Why two versions cannot run side by side: a device is on one field processor in the one and on
/// another in the other. Neither site could then release what the other had set there. So a
/// device has to leave the road with one version and come back with the next.
pub fn moved(one: &Routes, other: &Routes) -> Option<String> {
    let mut moved = one.iter().filter_map(|(device, field)| {
        let there = other.get(device).filter(|there| *there != field)?;
        Some(format!(
            "{device} is on {field}, but on {there} in the version of the other site: first add a \
             version without it"
        ))
    });
    moved.next()
}

fn identifier<'a>(line: &Line, word: &'a str) -> Result<&'a str, BadSettings> {
    token(word).map_err(|error| line.wrong(error))
}

fn at_least_one(line: &Line, word: &str) -> Result<u32, BadSettings> {
    match line.parse(word)? {
        0 => Err(line.wrong("zero makes no sense here")),
        number => Ok(number),
    }
}

fn corridor<'a>(
    road: &'a mut RoadModel,
    line: &Line,
    id: &str,
) -> Result<&'a mut Corridor, BadSettings> {
    let corridor = road.corridors.get_mut(&CorridorId::new(id));
    corridor.ok_or_else(|| line.wrong(format!("no corridor {id} before this line")))
}

/// `speed ID`, `message ID` and `lane NUMBER ID`, in any order.
fn gantry(line: &Line, position: &str, signs: &[String], lanes: u8) -> Result<Gantry, BadSettings> {
    let mut gantry = Gantry {
        position_m: line.parse(position)?,
        ..Gantry::default()
    };
    let mut words = signs.iter().map(String::as_str);
    while let Some(kind) = words.next() {
        let mut next = || words.next().ok_or_else(|| line.wrong("a sign is missing"));
        let replaced = match kind {
            "speed" => gantry.speed.replace(identifier(line, next()?)?.into()),
            "message" => gantry.message.replace(identifier(line, next()?)?.into()),
            "lane" => {
                let lane = line.parse(next()?)?;
                if !(1..=lanes).contains(&lane) {
                    return Err(line.wrong(format!("there is no lane {lane}")));
                }
                gantry.lanes.insert(lane, identifier(line, next()?)?.into())
            }
            _ => return Err(line.wrong(format!("{kind:?}: use speed, lane or message"))),
        };
        if replaced.is_some() {
            return Err(line.wrong(format!("a second {kind} sign in one place")));
        }
    }
    Ok(gantry)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// AC1.
    #[test]
    fn the_example_is_read() {
        let (road, routes) = read_road(include_str!("../../../deploy/config/road.conf")).unwrap();
        let corridor = &road.corridors["north"];
        assert_eq!((corridor.normal_kmh, corridor.lanes), (100, 2));
        assert_eq!(corridor.gantries.len(), 3);
        assert_eq!(corridor.gantries[0].lanes[&2], "lane1b".into());
        assert_eq!(corridor.stations["det1"], 750);
        assert_eq!(routes["speed1"], "fp1".into());
        assert_eq!(road.canary, Some("canary1".into()));
        assert!(routes.contains_key("canary1"));
    }

    #[test]
    fn mistakes_are_refused() {
        let good = "version 1\ncorridor n 100 20 2\n";
        assert!(read_road(good).is_ok());
        for (added, problem) in [
            ("version 2", "line 3: version: may be given only once"),
            ("corridor n 100 20 2", "there already"),
            ("corridor m 100 0 2", "zero"),
            ("corridor m 100 20 many", "many"),
            ("gantry s 100", "no corridor s"),
            ("gantry n 100 lane 3 l\nfield-processor f l", "no lane 3"),
            ("gantry n 100 lane 0 l\nfield-processor f l", "no lane 0"),
            ("gantry n 100 lane 1", "a sign is missing"),
            (
                "gantry n 100 speed s speed t\nfield-processor f s t",
                "second speed",
            ),
            ("gantry n 100 door d", "door"),
            ("gantry n 100 speed s", "line 3: gantry: s is not wired"),
            ("field-processor f s", "s is wired, but"),
            (
                "station n 5 d\nstation n 6 d\nfield-processor f d",
                "somewhere else",
            ),
            (
                "station n 5 d\nfield-processor f d\nfield-processor g d",
                "wired already",
            ),
            ("tunnel t", "no such setting"),
            ("canary c", "c is not wired"),
            ("canary c\ncanary d\nfield-processor f c d", "only once"),
            (
                "gantry n 100 message c\ncanary c\nfield-processor f c",
                "somewhere else",
            ),
        ] {
            let error = read_road(&format!("{good}{added}")).unwrap_err();
            assert!(error.to_string().contains(problem), "{added}: {error}");
        }
        assert!(read_road("corridor n 100 20 2").is_err());
    }

    proptest! {
        #[test]
        fn no_file_makes_it_panic(
            lines in proptest::collection::vec(
                "(version|corridor|gantry|station|field-processor)( n| [0-9]{1,12}| speed| lane| s| \"\")*",
                0..10,
            )
        ) {
            let _ = read_road(&lines.join("\n"));
        }
    }
}
