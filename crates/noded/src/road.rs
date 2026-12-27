use std::collections::{BTreeMap, BTreeSet};

use caudalis_control::{Corridor, Gantry, Join, LaneChange, Plate, RoadModel, Side, StaticSign};
use caudalis_gateway::Routes;
use caudalis_host::{BadSettings, Line, Once, read_settings, token};
use caudalis_proto::{CorridorId, DeviceId};

use crate::groups::Groups;

/// Reads the road and the wiring of its devices (spec 009, A3).
/// `deploy/config/road.conf` explains each line.
pub fn read_road(text: &str) -> Result<(RoadModel, Routes), BadSettings> {
    read_road_and_notes(text).map(|(road, routes, _)| (road, routes))
}

/// The same, and what an administrator should look at before the road is used: each place that more than one
/// `gantry` line names. It is read as one gantry (spec 043, A6).
pub fn read_road_and_notes(text: &str) -> Result<(RoadModel, Routes, Vec<String>), BadSettings> {
    // The signs of each place that more than one line names, in the order of the file.
    let mut shared: BTreeMap<(CorridorId, u32), Vec<DeviceId>> = BTreeMap::new();
    let mut once = Once::default();
    let mut road = RoadModel::default();
    let mut routes = Routes::new();
    // Every device on a road, and the line that puts it there.
    let mut placed: Vec<(DeviceId, Line)> = Vec::new();
    // Every ramp, and the line that says where it leads.
    let mut ramps: Vec<(CorridorId, Line)> = Vec::new();
    let mut groups = Groups::default();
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
                    // Without a lane every incident would close the whole road: all of none are blocked.
                    lanes: match line.parse(lanes)? {
                        0 => return Err(line.wrong("zero makes no sense here")),
                        lanes => lanes,
                    },
                    limits: BTreeMap::new(),
                    max_distance_m: None,
                    joins: None,
                    lane_changes: BTreeMap::new(),
                    exits: BTreeMap::new(),
                    static_signs: Vec::new(),
                    gantries: Vec::new(),
                    stations: Default::default(),
                };
                let id = identifier(&line, id)?.into();
                if road.corridors.insert(id, corridor).is_some() {
                    return Err(line.wrong("this corridor is there already"));
                }
            }
            "limit" => {
                let [id, from, kmh] = line.exactly()?;
                let corridor = corridor(&mut road, &line, id)?;
                let (from, kmh) = (line.parse(from)?, at_least_one(&line, kmh)?);
                if corridor.limits.insert(from, kmh).is_some() {
                    return Err(line.wrong("a second limit from one place on"));
                }
            }
            "lanes" => {
                let [id, from, lanes, side] = line.exactly()?;
                let corridor = corridor(&mut road, &line, id)?;
                if !corridor.gantries.is_empty() {
                    return Err(line.wrong("put this before the signs of the corridor"));
                }
                let side = match side {
                    "left" => Side::Left,
                    "right" => Side::Right,
                    _ => return Err(line.wrong(format!("{side:?}: use left or right"))),
                };
                let lanes = match line.parse(lanes)? {
                    0 => return Err(line.wrong("zero makes no sense here")),
                    lanes => lanes,
                };
                let (from, change) = (line.parse(from)?, LaneChange { lanes, side });
                if corridor.lane_changes.insert(from, change).is_some() {
                    return Err(line.wrong("a second change of the lanes at one place"));
                }
            }
            "exit" => {
                let [id, position, name] = line.exactly()?;
                let position = at_least_one(&line, position)?;
                if name.trim().is_empty() {
                    return Err(line.wrong("the exit has no name"));
                }
                let exits = &mut corridor(&mut road, &line, id)?.exits;
                if exits.insert(position, name.to_owned()).is_some() {
                    return Err(line.wrong("a second exit at one place"));
                }
            }
            "group-within" => {
                once.check(&line)?;
                groups.within_m = Some(line.only()?);
            }
            "group" => {
                let ([], signs) = line.first()?;
                let signs = signs.iter().map(|sign| Ok(identifier(&line, sign)?.into()));
                let signs = signs.collect::<Result<_, BadSettings>>()?;
                groups.by_hand.push((signs, line));
            }
            "max-distance" => {
                let [id, metres] = line.exactly()?;
                let corridor = corridor(&mut road, &line, id)?;
                let metres = at_least_one(&line, metres)?;
                if corridor.max_distance_m.replace(metres).is_some() {
                    return Err(line.wrong("this corridor has one already"));
                }
            }
            "joins" => {
                let [id, length, onto, position] = line.exactly()?;
                corridor(&mut road, &line, onto)?;
                let join = Join {
                    length_m: line.parse(length)?,
                    corridor: onto.into(),
                    position_m: line.parse(position)?,
                };
                if corridor(&mut road, &line, id)?
                    .joins
                    .replace(join)
                    .is_some()
                {
                    return Err(line.wrong("this corridor leads somewhere already"));
                }
                ramps.push((id.into(), line));
            }
            "static" => {
                let [id, position, kind, shows] = line.exactly()?;
                let plate = match kind {
                    "limit" => Plate::Limit(at_least_one(&line, shows)?),
                    "text" => Plate::Text(shows.to_owned()),
                    _ => return Err(line.wrong(format!("{kind:?}: use limit or text"))),
                };
                let position_m = line.parse(position)?;
                let sign = StaticSign { position_m, plate };
                corridor(&mut road, &line, id)?.static_signs.push(sign);
            }
            "gantry" => {
                let ([id, position], signs) = line.first()?;
                let corridor = corridor(&mut road, &line, id)?;
                let gantry = gantry(&line, position, signs, corridor)?;
                let signs = |gantry: &Gantry| {
                    let signs = gantry.speed.iter().chain(gantry.lanes.values());
                    signs.chain(&gantry.message).cloned().collect::<Vec<_>>()
                };
                let new = signs(&gantry);
                placed.extend(new.iter().map(|sign| (sign.clone(), line.clone())));
                // The same drivers read all signs of one place at once, whichever line names them. So they are
                // one gantry, and one step of a taper (spec 043, A6).
                let at = gantry.position_m;
                match corridor.gantries.iter_mut().find(|g| g.position_m == at) {
                    Some(there) => {
                        let place = (CorridorId::new(id), at);
                        let named = shared.entry(place).or_insert_with(|| signs(there));
                        named.extend(new);
                        join(there, gantry, &line)?;
                    }
                    None => corridor.gantries.push(gantry),
                }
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
    groups.apply(&mut road)?;
    for (id, line) in &ramps {
        check_ramp(&road, id, line)?;
    }
    if let Some((sign, next)) = road.too_steep() {
        return Err(BadSettings {
            line: 0,
            problem: format!(
                "the normal limit drops from {sign} to {next} by more than the largest step"
            ),
        });
    }
    let notes = shared.iter().map(|((corridor, at), signs)| {
        let signs: Vec<_> = signs.iter().map(DeviceId::as_str).collect();
        let signs = signs.join(", ");
        format!(
            "{corridor} at {at} m: more than one gantry line names this place. Its signs are read as one gantry, \
             with one limit for all that show a speed: {signs}"
        )
    });
    let notes = notes.collect();
    Ok((road, routes, notes))
}

/// Everything on a ramp is before its end, and it does not lead back to itself (spec 031, A8).
fn check_ramp(road: &RoadModel, id: &CorridorId, line: &Line) -> Result<(), BadSettings> {
    let joins = |id: &CorridorId| road.corridors.get(id).and_then(|c| c.joins.as_ref());
    let Some((ramp, end)) = road.corridors.get(id).zip(joins(id).map(|j| j.length_m)) else {
        return Ok(());
    };
    let gantries = ramp.gantries.iter().map(|g| g.position_m);
    let signs = ramp.static_signs.iter().map(|s| s.position_m);
    let ramps = road.corridors.values().filter_map(|c| c.joins.as_ref());
    let ramps = ramps.filter(|join| join.corridor == *id);
    let places = gantries.chain(signs).chain(ramp.stations.values().copied());
    let mut places = places
        .chain(ramp.limits.keys().copied())
        .chain(ramp.lane_changes.keys().copied())
        .chain(ramp.exits.keys().copied())
        .chain(ramps.map(|join| join.position_m));
    if let Some(place) = places.find(|place| *place > end) {
        return Err(line.wrong(format!("something is at {place}, after the end of {id}")));
    }
    let mut next = id;
    for _ in &road.corridors {
        match joins(next) {
            Some(join) if join.corridor == *id => {
                return Err(line.wrong(format!("{id} leads back to itself")));
            }
            Some(join) => next = &join.corridor,
            None => break,
        }
    }
    Ok(())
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

/// Puts the signs of another line on a gantry at the same place.
fn join(there: &mut Gantry, more: Gantry, line: &Line) -> Result<(), BadSettings> {
    there.speed.extend(more.speed);
    for (lane, sign) in more.lanes {
        if there.lanes.insert(lane, sign).is_some() {
            let problem = format!("a second lane sign for lane {lane} in one place");
            return Err(line.wrong(problem));
        }
    }
    if let Some(sign) = more.message
        && there.message.replace(sign).is_some()
    {
        return Err(line.wrong("a second message sign in one place"));
    }
    Ok(())
}

/// `speed ID`, `message ID` and `lane NUMBER ID`, in any order. Several speed signs stand from left to right (spec 035).
fn gantry(
    line: &Line,
    position: &str,
    signs: &[String],
    corridor: &Corridor,
) -> Result<Gantry, BadSettings> {
    let mut gantry = Gantry {
        position_m: line.parse(position)?,
        ..Gantry::default()
    };
    let lanes = corridor.lanes_at(gantry.position_m);
    let mut words = signs.iter().map(String::as_str);
    while let Some(kind) = words.next() {
        let mut next = || words.next().ok_or_else(|| line.wrong("a sign is missing"));
        let replaced = match kind {
            "speed" => {
                gantry.speed.push(identifier(line, next()?)?.into());
                None
            }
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
            ("corridor m 100 20 0", "zero"),
            ("corridor m 100 20 many", "many"),
            ("gantry s 100", "no corridor s"),
            ("gantry n 100 lane 3 l\nfield-processor f l", "no lane 3"),
            ("gantry n 100 lane 0 l\nfield-processor f l", "no lane 0"),
            ("gantry n 100 lane 1", "a sign is missing"),
            (
                "gantry n 100 speed s speed s\nfield-processor f s",
                "somewhere else",
            ),
            (
                "gantry n 100 message s message t\nfield-processor f s t",
                "second message",
            ),
            ("gantry n 100 door d", "door"),
            (
                "gantry n 100 lane 1 a\ngantry n 100 lane 1 b\nfield-processor f a b",
                "line 4: gantry: a second lane sign for lane 1 in one place",
            ),
            (
                "gantry n 100 message a\ngantry n 100 message b\nfield-processor f a b",
                "line 4: gantry: a second message sign in one place",
            ),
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
            ("limit n 100", "3 words expected"),
            ("limit n 100 0", "zero"),
            ("limit s 100 80", "no corridor s"),
            ("limit n 100 80\nlimit n 100 90", "line 4: limit: a second"),
            ("lanes n 100 0 left", "zero"),
            ("lanes n 100 1 middle", "use left or right"),
            ("lanes n 100 1 left\nlanes n 100 2 left", "second change"),
            (
                "lanes n 100 1 left\ngantry n 100 lane 2 l\nfield-processor f l",
                "no lane 2",
            ),
            (
                "gantry n 100 lane 2 l\nlanes n 100 1 left\nfield-processor f l",
                "before the signs",
            ),
            (
                "corridor m 100 20 2\njoins m 5 n 5\nlanes m 6 1 left",
                "at 6, after the end of m",
            ),
            ("max-distance n 0", "zero"),
            ("exit n 0 A", "zero"),
            ("exit m 5 A", "no corridor m"),
            ("exit n 5 \"\"", "no name"),
            ("exit n 5 A\nexit n 5 B", "a second exit"),
            (
                "corridor m 100 20 2\njoins m 5 n 5\nexit m 6 A",
                "at 6, after the end of m",
            ),
            ("max-distance n 5\nmax-distance n 6", "one already"),
            ("joins n 5 m 5", "no corridor m"),
            ("joins m 5 n 5", "no corridor m"),
            ("joins n 5 n 5", "line 3: joins: n leads back"),
            (
                "corridor m 100 20 2\njoins n 5 m 5\njoins n 5 m 6",
                "somewhere already",
            ),
            ("corridor m 100 20 2\njoins n 5 m 5\njoins m 5 n 5", "back"),
            (
                "corridor m 100 20 2\njoins m 5 n 5\nstatic m 6 text X",
                "at 6, after the end of m",
            ),
            (
                "corridor m 100 20 2\njoins m 5 n 5\ncorridor o 100 20 2\njoins o 5 m 6",
                "at 6, after the end of m",
            ),
            ("static n 5 limit 0", "zero"),
            ("static n 5 door 1", "door"),
            (
                "limit n 150 79\ngantry n 100 speed s\ngantry n 200 speed t\n\
                 field-processor f s t",
                "from s to t by more",
            ),
            (
                "corridor m 121 20 2\njoins m 150 n 90\ngantry m 100 speed s\n\
                 gantry n 100 speed t\nfield-processor f s t",
                "from s to t by more",
            ),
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

    /// What the example says about the optional lines can be read, too.
    #[test]
    fn the_optional_lines_of_the_example_are_read() {
        let example = include_str!("../../../deploy/config/road.conf");
        let known = [
            "limit ",
            "max-distance ",
            "corridor ",
            "joins ",
            "static ",
            "lanes ",
            "exit ",
            "group",
        ];
        let lines = example.lines().map(|line| {
            let hidden = line.strip_prefix('#').unwrap_or(line);
            let used = known.iter().any(|key| hidden.starts_with(key));
            if used { hidden } else { line }
        });
        let (road, _) = read_road(&lines.collect::<Vec<_>>().join("\n")).unwrap();
        let north = &road.corridors["north"];
        assert_eq!((north.normal_at(1_200), north.static_signs.len()), (80, 2));
        assert_eq!(north.max_distance_m, Some(5_000));
        assert!(road.corridors["north-ramp"].joins.is_some());
    }

    /// Spec 043, A6: the same drivers read all signs of one place at once, whichever line names them.
    #[test]
    fn inv_13_gantry_lines_at_one_place_are_one_gantry() {
        let text = "version 1\ncorridor n 100 20 2\ngantry n 500 speed s\ngantry n 700 speed left\n\
                    gantry n 700 speed right\ngantry n 700 message m\ngantry n 900 lane 1 a\n\
                    gantry n 900 lane 2 b\nfield-processor f s left right m a b\n";
        let (road, _, places) = read_road_and_notes(text).unwrap();
        let gantries = &road.corridors["n"].gantries;
        let signs = |at: u32| {
            let mut here = gantries.iter().filter(|g| g.position_m == at);
            let gantry = here.next().unwrap();
            assert!(here.next().is_none(), "{at}");
            let signs = gantry.speed.iter().chain(gantry.lanes.values());
            let signs = signs.chain(&gantry.message).map(DeviceId::as_str);
            signs.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(signs(500), "s");
        assert_eq!(signs(700), "left right m");
        assert_eq!(signs(900), "a b");
        // An administrator is told of each such place when the road is checked.
        assert_eq!(places.len(), 2, "{places:?}");
        assert!(places[0].contains("n at 700 m") && places[0].contains("left, right, m"));
        assert!(places[1].contains("n at 900 m"), "{places:?}");
        // The rule of spec 036 makes the same of speed signs that stand alone.
        let alone = "version 1\ncorridor n 100 20 2\ngantry n 500 speed s\ngantry n 700 speed left\n\
                     gantry n 700 speed right\nfield-processor f s left right\n";
        let grouped = format!("{alone}group-within 0\n");
        assert_eq!(read_road(&grouped).unwrap().0, read_road(alone).unwrap().0);
    }

    /// Spec 031, AC6.
    #[test]
    fn limits_ramps_and_static_signs_are_read() {
        let text = "version 1\ncorridor n 100 20 2\nlimit n 500 80\nmax-distance n 3000\n\
                    static n 40 text \"LOW GEAR\"\nstatic n 50 limit 80\n\
                    corridor ramp 60 20 1\njoins ramp 250 n 700\n";
        let (road, _) = read_road(text).unwrap();
        let north = &road.corridors["n"];
        assert_eq!([499, 500].map(|at| north.normal_at(at)), [100, 80]);
        assert_eq!((north.max_distance_m, &north.joins), (Some(3_000), &None));
        let plates: Vec<_> = north.static_signs.iter().map(|s| s.plate.clone()).collect();
        assert_eq!(plates, [Plate::Text("LOW GEAR".into()), Plate::Limit(80)]);
        let join = road.corridors["ramp"].joins.clone().unwrap();
        assert_eq!((join.length_m, join.position_m), (250, 700));
        assert_eq!(join.corridor, "n".into());
    }

    proptest! {
        #[test]
        fn no_file_makes_it_panic(
            lines in proptest::collection::vec(
                "(version|corridor|gantry|station|field-processor|limit|joins|static|max-distance|lanes|group|group-within)( n| [0-9]{1,12}| speed| lane| left| s| \"\")*",
                0..10,
            )
        ) {
            let _ = read_road(&lines.join("\n"));
        }
    }
}
