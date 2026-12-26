//! Specs 030 and 031: the South Eastern Freeway, as `data/sef/build.py` makes it.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use caudalis_control::{
    Gantry, Incident, IncidentKind, PlanEvent, PlanRules, PlanState, Plate, Proposal, RoadModel,
    step,
};
use caudalis_noded::read_road;
use caudalis_proto::field::LaneState;
use caudalis_proto::field::output_value::Value;

fn data(file: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/sef")).join(file)
}

fn read(file: &str) -> String {
    std::fs::read_to_string(data(file)).unwrap_or_default()
}

fn road() -> RoadModel {
    read_road(&read("road.conf")).unwrap().0
}

/// A line of `places.csv`.
struct Place {
    site: String,
    corridor: String,
    position_m: Option<u32>,
    limit_kmh: Option<u32>,
    devices: Vec<String>,
}

fn places() -> Vec<Place> {
    let text = read("places.csv");
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("site,corridor,position_m,limit_kmh,aadt,devices")
    );
    let place = |line: &str| {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 6, "{line}");
        Place {
            site: fields[0].to_owned(),
            corridor: fields[1].to_owned(),
            position_m: fields[2].parse().ok(),
            limit_kmh: fields[3].parse().ok(),
            devices: fields[5].split_whitespace().map(str::to_owned).collect(),
        }
    };
    lines.map(place).collect()
}

/// 030 AC1.
#[test]
fn every_published_sign_is_on_the_road() {
    let road = road();
    let stations = road.corridors.values().flat_map(|c| c.stations.keys());
    let on_road: BTreeSet<_> = road.signs().chain(stations).map(|d| d.as_str()).collect();
    let places = places();
    let mut published = BTreeSet::new();
    for place in &places {
        assert!(!place.devices.is_empty(), "{}", place.site);
        if let Some(corridor) = road.corridors.get(place.corridor.as_str()) {
            let mut gantries = corridor.gantries.iter();
            let device = place.devices[0].as_str().into();
            let holds =
                |g: &&Gantry| g.speed.contains(&device) || g.lanes.values().any(|s| *s == device);
            let gantry = gantries.find(holds).unwrap();
            let stands = gantry.stands_m.get(&device).copied();
            assert_eq!(Some(stands.unwrap_or(gantry.position_m)), place.position_m);
            // 035 AC3: a speed sign is a device by itself, whatever stands beside it.
            if let Some(number) = place.site.strip_prefix("VSS ") {
                assert_eq!(place.devices, [format!("VSS-{number}")]);
                assert!(gantry.speed.contains(&place.devices[0].as_str().into()));
            } else {
                let signs: Vec<_> = gantry.lanes.values().map(|s| s.as_str()).collect();
                assert_eq!(signs, place.devices, "{}", place.site);
            }
            // 031 AC8: the limit of each place is the published one. A group has the lowest of its signs' (036 A7).
            let normal = corridor.normal_at(gantry.position_m);
            match place.site.as_str() {
                "VSS 196" => assert_eq!((normal, place.limit_kmh), (80, Some(90))),
                site => assert_eq!(Some(normal), place.limit_kmh, "{site}"),
            }
        }
        for device in &place.devices {
            assert!(on_road.contains(device.as_str()), "{device}");
            published.insert(device.as_str());
        }
    }
    // One line for each site in the cuts.
    let signs = read("sources/signs.geojson");
    let bluetooth = read("sources/bluetooth.csv");
    let sites = signs.matches("\"installation_no\"").count() + bluetooth.lines().count() - 1;
    let named: BTreeSet<_> = places.iter().map(|p| &p.site).collect();
    assert_eq!((places.len(), named.len()), (sites, sites));
    assert!(sites > 70, "{sites}");
    // Whatever is not published says so.
    for device in on_road.difference(&published) {
        assert!(device.starts_with("SYNTH-"), "{device}");
    }
    assert!(published.iter().all(|device| !device.starts_with("SYNTH-")));
}

fn propose(corridor: &str, kind: IncidentKind, position_m: u32, blocked: &[u8]) -> Proposal {
    let state = PlanState {
        road: road(),
        ..PlanState::default()
    };
    let incident = Incident {
        id: "i1".into(),
        kind,
        corridor: corridor.into(),
        position_m,
        blocked_lanes: blocked.iter().copied().collect(),
    };
    step(state, PlanEvent::Incident(incident)).1.remove(0)
}

/// 036 AC2: the lanes of the freeway, by running distance.
#[test]
fn there_are_as_many_lanes_as_on_the_ground() {
    let road = road();
    let (out, inward) = (
        &road.corridors["sef-outbound"],
        &road.corridors["sef-inbound"],
    );
    // Before Crafers, at sites 071, 072 and 073, near Mount Barker, on Swanport Bridge, and after it.
    let places = [
        500, 5_000, 7_900, 8_372, 8_802, 9_176, 25_000, 71_500, 73_000,
    ];
    let lanes = places.map(|at| out.lanes_at(at));
    assert_eq!(lanes, [3, 3, 3, 2, 3, 2, 2, 1, 2]);
    let lanes = places.map(|at| inward.lanes_at(inbound(at)));
    assert_eq!(lanes, [3, 3, 3, 3, 3, 2, 2, 1, 2]);
    for (id, corridor) in &road.corridors {
        if corridor.joins.is_some() {
            assert_eq!(
                (corridor.lanes, corridor.lane_changes.len()),
                (1, 0),
                "{id}"
            );
        }
        for gantry in corridor.gantries.iter().filter(|g| !g.lanes.is_empty()) {
            // Dataset 2594 says how many signs some of the sites have, and they fit.
            let lanes: Vec<_> = gantry.lanes.keys().copied().collect();
            let there: Vec<_> = (1..=corridor.lanes_at(gantry.position_m)).collect();
            assert_eq!(lanes, there, "{id} {}", gantry.position_m);
        }
    }
}

/// 036 AC3: which speed signs of the freeway act together.
#[test]
fn speed_signs_within_100_m_act_together() {
    let road = road();
    let gantries = road.corridors.values().flat_map(|c| &c.gantries);
    let mut groups: Vec<_> = gantries
        .filter(|g| !g.speed.is_empty())
        .map(|g| {
            let signs = g
                .speed
                .iter()
                .map(|s| s.as_str().trim_start_matches("VSS-"));
            signs.collect::<Vec<_>>().join("+")
        })
        .collect();
    groups.sort();
    let expected = [
        "053+054", "055+056", "059+060", "067+068", "069+070", "073+074", "075+076", "151+152",
        "153+154", "155+156", "157+158", "159+160", "170", "173+174", "175+176", "177+178", "189",
        "193+194", "195+196",
    ];
    assert_eq!(groups, expected);
}

/// 031 AC8 and 032 A7: every ramp ends on the freeway.
#[test]
fn the_ramps_join_the_freeway() {
    let road = road();
    let ramps = road.corridors.iter();
    let ramps: Vec<_> = ramps
        .filter_map(|(id, c)| Some((id.as_str(), c.joins.as_ref()?)))
        .map(|(id, j)| (id, j.corridor.as_str(), j.position_m, j.length_m))
        .collect();
    let expected = [
        ("sef-bridgewater-ramp-inbound", "sef-inbound", 60_351, 600),
        ("sef-bridgewater-ramp-outbound", "sef-outbound", 14_314, 300),
        ("sef-crafers-ramp-inbound", "sef-inbound", 66_323, 460),
        ("sef-crafers-ramp-outbound", "sef-outbound", 8_599, 230),
        ("sef-measdays-ramp-outbound", "sef-outbound", 6_818, 900),
        ("sef-mount-osmond-ramp-inbound", "sef-inbound", 71_791, 220),
        ("sef-mount-osmond-ramp-outbound", "sef-outbound", 2_426, 210),
        ("sef-stirling-ramp-inbound", "sef-inbound", 64_691, 380),
        ("sef-stirling-ramp-outbound", "sef-outbound", 9_430, 600),
    ];
    assert_eq!(ramps, expected);
}

/// 037 AC3: the exits are where a ramp of the State's data leaves the carriageway, in order.
#[test]
fn the_exits_are_those_of_the_published_ramps() {
    let road = road();
    let exits = |id: &str| -> Vec<(u32, String)> {
        let exits = road.corridors[id].exits.iter();
        exits.map(|(at, name)| (*at, name.clone())).collect()
    };
    let (out, inward) = (exits("sef-outbound"), exits("sef-inbound"));
    assert_eq!((out.len(), inward.len()), (11, 10));
    let near = |found: &[(u32, String)], at| found.iter().any(|(m, _)| *m == at);
    // Spec 036 (A3) found the lanes of these two in another way.
    assert!(near(&out, 7_518) && near(&out, 8_979));
    // Traffic leaves before the ramp of the same interchange joins, if there is one.
    for (id, ramp) in &road.corridors {
        let Some(join) = &ramp.joins else {
            assert!(ramp.exits.keys().all(|at| *at < 73_740), "{id}");
            continue;
        };
        assert!(ramp.exits.is_empty());
        let name = id.as_str().trim_start_matches("sef-");
        let name = name.split("-ramp-").next().unwrap().replace('-', " ");
        let exits = &road.corridors[&join.corridor].exits;
        let own = exits.iter().find(|(_, exit)| exit.to_lowercase() == name);
        // Nobody can leave outbound at Measdays.
        match own {
            Some((at, _)) => assert!(*at < join.position_m, "{id}"),
            None => assert_eq!(id.as_str(), "sef-measdays-ramp-outbound"),
        }
    }
    let read_map = read("map.geojson");
    for (at, name) in out.iter().chain(&inward) {
        let entry = format!("{{\"at_m\": {at}, \"name\": \"{name}\"}}");
        assert!(read_map.contains(&entry), "{entry}");
    }
}

/// 037 AC1 on the freeway: wherever the road is closed, nobody is stopped before the last exit.
#[test]
fn no_closure_stops_traffic_before_an_exit() {
    let road = road();
    let mut diverted = 0;
    for id in ["sef-outbound", "sef-inbound"] {
        let corridor = &road.corridors[id];
        for position in (100..73_700).step_by(300) {
            let lanes: Vec<u8> = (1..=corridor.lanes_at(position)).collect();
            let plan = propose(id, IncidentKind::Collision, position, &lanes);
            let last = corridor.exits.range(..position).next_back();
            for gantry in corridor.gantries.iter().filter(|g| !g.lanes.is_empty()) {
                let shown = |sign| plan.devices.get(sign).map(|p| p.value.value.clone());
                let closed = Some(Some(Value::Lane(LaneState::Closed.into())));
                let all = gantry.lanes.values().all(|sign| shown(sign) == closed);
                let after = last.is_none_or(|(exit, _)| gantry.position_m >= *exit);
                assert!(!all || after, "{id} {position}: {}", gantry.position_m);
            }
            let text = plan.to_string();
            diverted += u32::from(text.contains("COLLISION AHEAD EXIT NOW"));
            assert!(
                last.is_none() || text.contains("EXIT NOW") || text.contains("warning:"),
                "{id} {position}"
            );
        }
    }
    assert!(diverted > 50, "{diverted}");
}

/// Outbound after Stirling. The message sign at 9,000 m stands just after that exit, so only the one at Crafers has words.
#[test]
fn inv_17_golden_sef_road_closed_after_stirling() {
    let proposal = propose("sef-outbound", IncidentKind::Collision, 10_500, &[1, 2]);
    golden("road-closed-after-stirling", &proposal);
}

/// Inbound on the descent. Every message sign that is needed is there.
#[test]
fn inv_17_golden_sef_road_closed_on_the_descent() {
    let proposal = propose(
        "sef-inbound",
        IncidentKind::Hazard,
        inbound(4_000),
        &[1, 2, 3],
    );
    golden("road-closed-on-the-descent", &proposal);
}

/// 031 AC8: the static signs whose text is published. A 60 for trucks is not a limit for everybody.
#[test]
fn the_static_signs_are_on_the_road() {
    let road = road();
    let signs = |id: &str| road.corridors[id].static_signs.clone();
    let (out, inward) = (signs("sef-outbound"), signs("sef-inbound"));
    let text = |plate: &Plate| match plate {
        Plate::Limit(kmh) => kmh.to_string(),
        Plate::Text(text) => text.clone(),
    };
    let listed = read("static-signs.csv");
    let listed = listed.lines().skip(1).filter(|line| !line.ends_with(','));
    let mut listed: Vec<_> = listed
        .map(|line| {
            let fields: Vec<_> = line.split(',').collect();
            (fields[1].parse().unwrap(), fields[6].to_owned())
        })
        .collect();
    let all = out.iter().chain(&inward);
    let mut all: Vec<_> = all.map(|s| (s.position_m, text(&s.plate))).collect();
    listed.sort();
    all.sort();
    assert_eq!(all, listed);
    assert!(all.len() > 80, "{}", all.len());
    // On the descent, no plate says less than what is published for all traffic.
    let corridor = &road.corridors["sef-inbound"];
    let descent = inward
        .iter()
        .filter(|s| (65_000..72_900).contains(&s.position_m));
    let mut trucks = 0;
    for sign in descent {
        match &sign.plate {
            Plate::Limit(kmh) => assert!(*kmh >= corridor.normal_at(sign.position_m), "{sign:?}"),
            Plate::Text(text) => trucks += u32::from(text.starts_with("60 All Trucks")),
        }
    }
    assert_eq!(trucks, 11);
}

/// 030 AC4.
#[test]
fn inv_13_no_plan_shows_more_than_the_published_limit() {
    let road = road();
    let places = places();
    let limits: BTreeMap<_, _> = places
        .iter()
        .flat_map(|p| p.devices.iter().map(|d| (d.as_str(), p.limit_kmh)))
        .collect();
    let mut speeds = 0;
    for (id, corridor) in &road.corridors {
        let mut gantries: Vec<_> = corridor.gantries.iter().collect();
        gantries.sort_by_key(|g| g.position_m);
        for kind in PlanRules::default().responses.into_keys() {
            for position in (0..=73_740).step_by(100) {
                let proposal = propose(id.as_str(), kind, position, &[1]);
                for (from_m, lane) in corridor.ways() {
                    // 033 A6: what the traffic in a lane reads. An arrow or a cross begins anew.
                    let mut before = None;
                    for gantry in &gantries {
                        let lane = corridor.lane_at(lane, from_m, gantry.position_m);
                        let own = gantry.lanes.get(&lane);
                        let beside = gantry.lanes.values().filter(|_| own.is_none());
                        for sign in gantry.speed.iter().chain(own).chain(beside) {
                            let shown = match proposal.devices.get(sign).map(|p| &p.value.value) {
                                Some(Some(Value::SpeedKmh(kmh))) => {
                                    speeds += 1;
                                    assert!(Some(*kmh) <= limits[sign.as_str()], "{sign}: {kmh}");
                                    *kmh
                                }
                                Some(_) if own == Some(sign) => {
                                    before = None;
                                    continue;
                                }
                                Some(_) => continue,
                                None => corridor.normal_at(gantry.position_m),
                            };
                            let drop = before.map_or(0, |kmh: u32| kmh.saturating_sub(shown));
                            assert!(
                                drop <= corridor.max_step_kmh,
                                "{id} {position}, lane {lane}: {shown} at {sign}"
                            );
                            before = Some(shown);
                        }
                    }
                }
            }
        }
    }
    assert!(speeds > 1_000, "{speeds}");
}

/// Set UPDATE_GOLDEN=1 to rewrite the files, and read the difference before committing it.
fn golden(name: &str, proposal: &Proposal) {
    let path = data("golden").join(format!("{name}.txt"));
    let actual = proposal.to_string();
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(actual, expected, "{} is out of date", path.display());
}

/// 031 AC8: a collision that far from any sign with a speed leaves them alone.
#[test]
fn a_collision_beyond_the_signs_sets_no_speed_sign() {
    let used = |position| {
        let proposal = propose("sef-outbound", IncidentKind::Collision, position, &[]);
        let values = proposal.devices.values().map(|p| &p.value.value);
        values
            .filter(|v| matches!(v, Some(Value::SpeedKmh(_))))
            .count()
    };
    // The last lane-use signs outbound are at 9,176. Three gantries slow traffic down.
    assert_eq!((used(14_176), used(14_177), used(40_000)), (7, 0, 0));
}

/// 031 AC3: the sign on the ramp from Crafers takes part.
#[test]
fn inv_17_golden_sef_collision_after_the_crafers_ramp() {
    let proposal = propose("sef-inbound", IncidentKind::Collision, inbound(7_100), &[1]);
    assert!(proposal.devices.contains_key("VSS-170"));
    golden("collision-after-the-crafers-ramp", &proposal);
}

/// Where a running distance is on the way to Adelaide.
fn inbound(running_m: u32) -> u32 {
    73_740 - running_m
}

#[test]
fn inv_17_golden_sef_collision_on_the_descent() {
    let proposal = propose("sef-inbound", IncidentKind::Collision, inbound(5_000), &[1]);
    golden("collision-on-the-descent", &proposal);
}

#[test]
fn inv_17_golden_sef_breakdown_in_the_heysen_tunnel() {
    let proposal = propose("sef-outbound", IncidentKind::Breakdown, 4_400, &[2]);
    golden("breakdown-in-the-heysen-tunnel", &proposal);
}

#[test]
fn inv_17_golden_sef_all_lanes_blocked_before_the_toll_gate() {
    let proposal = propose(
        "sef-inbound",
        IncidentKind::Collision,
        inbound(1_100),
        &[1, 2, 3],
    );
    golden("all-lanes-blocked-before-the-toll-gate", &proposal);
}

#[test]
fn inv_17_golden_sef_roadworks_between_stirling_and_crafers() {
    let proposal = propose(
        "sef-inbound",
        IncidentKind::Roadworks,
        inbound(8_500),
        &[1, 2],
    );
    // The road has three lanes there, and two before Stirling, of which the left one is lane 2 further on.
    golden("roadworks-between-stirling-and-crafers", &proposal);
}

#[test]
fn inv_17_golden_sef_congestion_after_the_mount_osmond_interchange() {
    let proposal = propose("sef-outbound", IncidentKind::Congestion, 2_800, &[]);
    golden("congestion-after-the-mount-osmond-interchange", &proposal);
}
