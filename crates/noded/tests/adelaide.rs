//! Spec 038: the motorways of Adelaide, as `data/adelaide/build.py` makes them.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use caudalis_control::{
    Corridor, Incident, IncidentKind, PlanEvent, PlanState, Proposal, RoadModel, step,
};
use caudalis_noded::read_road;
use caudalis_proto::field::output_value::Value;

fn read(file: &str) -> String {
    let data = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"));
    std::fs::read_to_string(data.join(file)).unwrap()
}

fn road() -> RoadModel {
    read_road(&read("adelaide/road.conf")).unwrap().0
}

/// AC1: each site of dataset 2594 has a line, and its signs are on the road unless it is one of the 14 left out.
#[test]
fn every_published_sign_is_on_the_road_or_left_out() {
    let road = road();
    let on_road: BTreeSet<_> = road.signs().map(|sign| sign.as_str().to_owned()).collect();
    let places = read("adelaide/places.csv");
    let mut published = BTreeSet::new();
    let (mut sites, mut left_out) = (BTreeSet::new(), BTreeSet::new());
    for place in places.lines().skip(1).filter(|p| !p.starts_with("BT ")) {
        let fields: Vec<_> = place.split(',').collect();
        assert!(sites.insert(fields[0].to_owned()), "{place}");
        let corridor = road.corridors.get(fields[1]);
        match corridor {
            None => _ = left_out.insert(fields[0]),
            Some(corridor) => {
                for device in fields[5].split(' ') {
                    let on = corridor.gantries.iter().any(|gantry| {
                        let mut signs = gantry.speed.iter().chain(gantry.lanes.values());
                        signs.any(|sign| sign.as_str() == device)
                    });
                    assert!(on, "{device} is not on {}", fields[1]);
                    published.insert(device.to_owned());
                }
            }
        }
    }
    let left_out: Vec<_> = left_out.into_iter().collect();
    let rural = [
        571, 572, 573, 574, 577, 578, 579, 580, 581, 582, 583, 584, 585, 586,
    ];
    assert_eq!(left_out, rural.map(|n| format!("VSS {n}")));
    let sources = ["sef", "adelaide"].map(|part| read(&format!("{part}/sources/signs.geojson")));
    let count = sources.map(|text| text.matches("\"installation_no\"").count());
    assert_eq!((count, sites.len()), ([69, 188], 257));
    // Whatever is not published says so.
    for device in on_road.difference(&published) {
        assert!(device.starts_with("SYNTH-"), "{device}");
    }
}

/// AC2: the freeway in it is that of `data/sef`, with loops that are made up (spec 045, A11).
#[test]
fn the_freeway_is_the_same() {
    let freeway = read_road(&read("sef/road.conf")).unwrap().0;
    let road = road();
    assert!(road.corridors.len() > freeway.corridors.len() + 60);
    for (id, corridor) in &freeway.corridors {
        let mut same = road.corridors[id].clone();
        let made_up = |station: &str| station.starts_with("SYNTH-LOOP-");
        same.stations.retain(|id, _| !made_up(id.as_str()));
        assert_eq!(&same, corridor, "{id}");
    }
}

/// AC2: where traffic can leave the three motorways, in the direction of travel.
#[test]
fn the_exits_are_in_order() {
    let road = road();
    let exits = |id: &str| -> Vec<String> { road.corridors[id].exits.values().cloned().collect() };
    assert_eq!(
        exits("nsm-southbound"),
        [
            "Angle Vale Road",
            "Curtis Road",
            "Heaslip Road",
            "Port Wakefield Road",
            "Bolivar",
            "Port River Expressway",
            "South Road at Wingfield",
            "Regency Road",
            "South Road at Croydon",
        ]
    );
    assert_eq!(
        exits("sx-northbound"),
        [
            "Beach Road",
            "Sherriffs Road",
            "Majors Road",
            "Marion Road",
            "Bedford Park",
            "Ayliffes Road",
            "Tonsley Boulevard",
        ]
    );
    // As many ramps join as the State's data has.
    let onto = |id: &str| {
        let joins = road.corridors.values().filter_map(|c| c.joins.as_ref());
        joins.filter(|join| join.corridor.as_str() == id).count()
    };
    let ways = [
        "nsm-southbound",
        "nsm-northbound",
        "sx-southbound",
        "sx-northbound",
    ];
    assert_eq!(ways.map(onto), [13, 10, 6, 6]);
}

/// AC4 and A6: the lanes at places whose number is known from more than one source.
#[test]
fn there_are_as_many_lanes_as_on_the_ground() {
    let road = road();
    let lanes = |id: &str, places: &[u32]| -> Vec<u8> {
        let corridor = &road.corridors[id];
        places.iter().map(|at| corridor.lanes_at(*at)).collect()
    };
    // The Northern Expressway, the Northern Connector, the Superway, and at Torrens Road.
    let places = [10_000, 30_000, 38_000, 42_000];
    assert_eq!(lanes("nsm-southbound", &places), [2, 3, 3, 3]);
    let back = places.map(|at| 45_370 - at);
    assert_eq!(lanes("nsm-northbound", &back), [2, 3, 3, 3]);
    // Before and after Reynella.
    assert_eq!(lanes("sx-southbound", &[5_000, 15_000]), [3, 2]);
    // Northbound the fourth begins at Majors Road, as the owner says.
    let places = [5_000, 13_000, 14_500, 14_520, 18_300, 18_500];
    assert_eq!(lanes("sx-northbound", &places), [2, 3, 3, 4, 4, 2]);
    for (id, corridor) in &road.corridors {
        for gantry in corridor.gantries.iter().filter(|g| !g.lanes.is_empty()) {
            let signs: Vec<_> = gantry.lanes.keys().copied().collect();
            let there: Vec<_> = (1..=corridor.lanes_at(gantry.position_m)).collect();
            assert_eq!(signs, there, "{id} {}", gantry.position_m);
        }
    }
}

fn propose(road: &RoadModel, corridor: &str, position_m: u32, blocked: &[u8]) -> Proposal {
    let state = PlanState {
        road: road.clone(),
        ..PlanState::default()
    };
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: corridor.into(),
        position_m,
        blocked_lanes: blocked.iter().copied().collect(),
    };
    step(state, PlanEvent::Incident(incident)).1.remove(0)
}

/// AC3: wherever something happens there is a plan. None asks for more than the usual limit, and no lane has a drop of more
/// than a step without a warning.
#[test]
fn inv_13_a_plan_everywhere_keeps_to_the_limits() {
    let road = road();
    let (mut plans, mut speeds) = (0, 0);
    for (id, corridor) in &road.corridors {
        // The freeway has a test of its own.
        if id.as_str().starts_with("sef-") {
            continue;
        }
        let last = corridor.gantries.iter().map(|g| g.position_m + 2_000).max();
        let end = corridor.joins.as_ref().map(|join| join.length_m).or(last);
        for position_m in (100..=end.unwrap()).step_by(300) {
            let all: Vec<u8> = (1..=corridor.lanes_at(position_m)).collect();
            for blocked in [&all[..1], &all] {
                let plan = propose(&road, id.as_str(), position_m, blocked);
                plans += 1;
                let warned = !plan.warnings.is_empty();
                for (on, corridor) in &road.corridors {
                    speeds += check(&plan, on.as_str(), corridor, warned);
                }
            }
        }
    }
    assert!(plans > 1_000 && speeds > 10_000, "{plans}, {speeds}");
}

/// What traffic reads in each lane of a corridor under a plan. Gives how many speeds the plan sets there.
fn check(plan: &Proposal, id: &str, corridor: &Corridor, warned: bool) -> u32 {
    let touched = |sign| plan.devices.contains_key(sign);
    let mut signs = corridor.gantries.iter();
    if !signs.any(|g| g.speed.iter().chain(g.lanes.values()).any(touched)) {
        return 0;
    }
    let mut speeds = 0;
    let mut gantries: Vec<_> = corridor.gantries.iter().collect();
    gantries.sort_by_key(|g| g.position_m);
    let place = format!(
        "{} {} on {id}",
        plan.incident.corridor, plan.incident.position_m
    );
    for (from_m, lane) in corridor.ways() {
        let mut before = None;
        for gantry in &gantries {
            let lane = corridor.lane_at(lane, from_m, gantry.position_m);
            let usual = corridor.normal_at(gantry.position_m);
            let own = gantry.lanes.get(&lane);
            for sign in gantry.speed.iter().chain(own) {
                let shown = match plan.devices.get(sign).map(|p| &p.value.value) {
                    Some(Some(Value::SpeedKmh(kmh))) => {
                        speeds += 1;
                        assert!(*kmh <= usual, "{place}: {sign} shows {kmh}");
                        *kmh
                    }
                    // An arrow or a cross begins anew.
                    Some(_) => {
                        before = None;
                        continue;
                    }
                    None => usual,
                };
                let drop = before.map_or(0, |kmh: u32| kmh.saturating_sub(shown));
                let small = drop <= corridor.max_step_kmh;
                assert!(small || warned, "{place}, lane {lane}: {shown} at {sign}");
                before = Some(shown);
            }
        }
    }
    speeds
}

/// Set UPDATE_GOLDEN=1 to rewrite the files, and read the difference before committing it.
fn golden(name: &str, plan: &Proposal) {
    let data = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"));
    let path = data.join(format!("adelaide/golden/{name}.txt"));
    let actual = plan.to_string();
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(actual, expected, "{} is out of date", path.display());
}

/// AC5: lane 1 of the Superway, before the off-ramp to Regency Road.
#[test]
fn inv_17_golden_adelaide_collision_on_the_superway() {
    golden(
        "collision-on-the-superway",
        &propose(&road(), "nsm-southbound", 38_800, &[1]),
    );
}

/// AC5: the Northern Connector is closed, so traffic leaves at Waterloo Corner or Port Wakefield Road.
#[test]
fn inv_17_golden_adelaide_northern_connector_closed() {
    golden(
        "northern-connector-closed",
        &propose(&road(), "nsm-northbound", 20_500, &[1, 2, 3]),
    );
}

/// AC5: the three speed signs of one site on the Southern Expressway show the same.
#[test]
fn inv_17_golden_adelaide_collision_on_the_southern_expressway() {
    golden(
        "collision-on-the-southern-expressway",
        &propose(&road(), "sx-northbound", 16_700, &[3]),
    );
}
