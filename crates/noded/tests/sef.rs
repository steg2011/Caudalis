//! Spec 030: the South Eastern Freeway, as `data/sef/build.py` makes it.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use caudalis_control::{
    Incident, IncidentKind, PlanEvent, PlanRules, PlanState, Proposal, RoadModel, step,
};
use caudalis_noded::read_road;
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
    left_out: String,
}

fn places() -> Vec<Place> {
    let text = read("places.csv");
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("site,corridor,position_m,limit_kmh,aadt,devices,left_out")
    );
    let place = |line: &str| {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 7, "{line}");
        Place {
            site: fields[0].to_owned(),
            corridor: fields[1].to_owned(),
            position_m: fields[2].parse().ok(),
            limit_kmh: fields[3].parse().ok(),
            devices: fields[5].split_whitespace().map(str::to_owned).collect(),
            left_out: fields[6].to_owned(),
        }
    };
    lines.map(place).collect()
}

/// AC1.
#[test]
fn every_published_sign_is_on_the_road_or_left_out() {
    let road = road();
    let stations = road.corridors.values().flat_map(|c| c.stations.keys());
    let on_road: BTreeSet<_> = road.signs().chain(stations).map(|d| d.as_str()).collect();
    let places = places();
    let mut published = BTreeSet::new();
    for place in &places {
        assert_eq!(
            place.devices.is_empty(),
            !place.left_out.is_empty(),
            "{}",
            place.site
        );
        if let Some(corridor) = road.corridors.get(place.corridor.as_str()) {
            let mut gantries = corridor.gantries.iter();
            let gantry = gantries.find(|g| Some(g.position_m) == place.position_m);
            let gantry = gantry.unwrap();
            let signs = gantry.speed.iter().chain(gantry.lanes.values());
            let signs: Vec<_> = signs.map(|sign| sign.as_str()).collect();
            assert_eq!(signs, place.devices, "{}", place.site);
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

/// AC4.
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
        let mut signs: Vec<_> = corridor
            .gantries
            .iter()
            .filter_map(|g| Some((g.position_m, g.speed.as_ref()?)))
            .collect();
        signs.sort();
        for kind in PlanRules::default().responses.into_keys() {
            for position in (0..=73_740).step_by(100) {
                let proposal = propose(id.as_str(), kind, position, &[1]);
                let shown = signs.iter().map(|(_, sign)| {
                    match proposal.devices.get(*sign).map(|p| &p.value.value) {
                        Some(Some(Value::SpeedKmh(kmh))) => {
                            speeds += 1;
                            assert!(Some(*kmh) <= limits[sign.as_str()], "{sign}: {kmh}");
                            *kmh
                        }
                        _ => corridor.normal_kmh,
                    }
                });
                let shown: Vec<_> = shown.collect();
                for pair in shown.windows(2) {
                    let drop = pair[0].saturating_sub(pair[1]);
                    assert!(drop <= corridor.max_step_kmh, "{id} {position}: {shown:?}");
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

/// Where a running distance is on the way to Adelaide.
fn inbound(running_m: u32) -> u32 {
    73_740 - running_m
}

#[test]
fn inv_17_golden_sef_accident_on_the_descent() {
    let proposal = propose("sef-inbound", IncidentKind::Accident, inbound(5_000), &[1]);
    golden("accident-on-the-descent", &proposal);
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
        IncidentKind::Accident,
        inbound(1_100),
        &[1, 2, 3],
    );
    golden("all-lanes-blocked-before-the-toll-gate", &proposal);
}

/// Lane 1 has no sign at the sites with two signs.
#[test]
fn inv_17_golden_sef_roadworks_between_stirling_and_crafers() {
    let proposal = propose(
        "sef-inbound",
        IncidentKind::Roadworks,
        inbound(8_500),
        &[1, 2],
    );
    golden("roadworks-between-stirling-and-crafers", &proposal);
}

#[test]
fn inv_17_golden_sef_queue_after_the_mount_osmond_interchange() {
    let proposal = propose("sef-outbound", IncidentKind::Queue, 2_800, &[]);
    golden("queue-after-the-mount-osmond-interchange", &proposal);
}
