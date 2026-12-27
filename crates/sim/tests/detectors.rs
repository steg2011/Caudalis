//! Spec 045: what cameras see and road loops measure stands as an alarm at every node.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_fp_agent::Reading;
use caudalis_proto::DeviceId;
use caudalis_proto::alarm::{Alarm, Priority};
use caudalis_proto::plugin::{Camera, Detection, Incident, Seen};
use caudalis_sim::{Endpoint, LinkProfile, World, WorldConfig, check};

/// After this an alarm that is over has ended.
const CALM: u64 = 6;
const SITES: [&str; 4] = ["a1", "a2", "b1", "b2"];
const FREE: Reading = reading(20, 95, 50);
const SLOW: Reading = reading(15, 20, 380);
const STANDING: Reading = reading(0, 0, 950);

const fn reading(vehicles: u32, speed_kmh: u32, occupancy_permille: u32) -> Reading {
    Reading {
        vehicles,
        speed_kmh,
        occupancy_permille,
    }
}

fn settled() -> World {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    for station in world.stations() {
        world.set_traffic(&station, Some(FREE));
    }
    world.run_for(Duration::from_secs(60));
    world
}

/// The alarms that stand. Every node has the same ones.
fn standing(world: &World) -> Vec<Alarm> {
    let [first, others @ ..] = SITES.map(|node| {
        let core = world.core(&Endpoint::new(node)).unwrap();
        let shown = core.alarm_list().shown().into_iter();
        let standing = shown.filter(|alarm| alarm.ended_ms == 0);
        standing.cloned().collect::<Vec<_>>()
    });
    let keys = |alarms: &[Alarm]| -> Vec<_> { alarms.iter().map(|a| a.key.clone()).collect() };
    for other in others {
        assert_eq!(keys(&other), keys(&first));
    }
    first
}

fn keys(world: &World) -> Vec<String> {
    let alarms = standing(world).into_iter();
    alarms.map(|alarm| alarm.key).collect()
}

/// An integration tells every node what its cameras see, once a second.
fn tell(world: &mut World, seen: &Seen, seconds: u64) {
    for _ in 0..seconds {
        for node in SITES {
            world.act(&Endpoint::new(node), |core, now| {
                core.on_seen(now.uptime, "cascade", seen);
                ((), Vec::new())
            });
        }
        world.run_for(Duration::from_secs(1));
    }
}

fn camera(world: &World, number: u32) -> Camera {
    let corridor = world.first_road().corridors.keys().next().unwrap().clone();
    Camera {
        camera_id: format!("cam{number}"),
        corridor: corridor.as_str().to_owned(),
        position_m: 1_000 + number * 100,
        healthy: true,
        detections: Vec::new(),
    }
}

fn seen(cameras: impl IntoIterator<Item = Camera>) -> Seen {
    Seen {
        failure: String::new(),
        cameras: cameras.into_iter().collect(),
    }
}

/// AC4.
#[test]
fn what_a_camera_sees_is_an_alarm_at_every_node_until_it_is_gone() {
    let mut world = settled();
    let calm = camera(&world, 1);
    tell(&mut world, &seen([calm.clone()]), CALM);
    assert_eq!(keys(&world), Vec::<String>::new());

    let detection = |incident: Incident, lanes: &[u32]| Detection {
        incident: incident.into(),
        lanes: lanes.into(),
    };
    let detections = vec![
        detection(Incident::StoppedVehicle, &[2]),
        detection(Incident::WrongWay, &[]),
    ];
    let alert = Camera {
        detections,
        ..calm.clone()
    };
    tell(&mut world, &seen([alert]), CALM);
    let alarms = standing(&world);
    let what: Vec<_> = alarms
        .iter()
        .map(|a| (a.key.as_str(), a.priority()))
        .collect();
    let expected = [
        ("camera_sees/cam1/wrong_way", Priority::Critical),
        ("camera_sees/cam1/stopped_vehicle", Priority::High),
    ];
    assert_eq!(what, expected);
    let place = alarms[1].place.as_ref().unwrap();
    assert_eq!(
        (place.corridor.as_str(), place.position_m),
        (calm.corridor.as_str(), 1_100)
    );
    assert_eq!(place.lanes, [2]);

    tell(&mut world, &seen([calm]), CALM);
    assert_eq!(keys(&world), Vec::<String>::new());
    assert_eq!(check(&world.finish()), []);
}

/// AC5.
#[test]
fn cameras_that_fail_are_an_alarm_and_one_cause_is_one() {
    let mut world = settled();
    let cameras: Vec<_> = (0..8).map(|number| camera(&world, number)).collect();
    tell(&mut world, &seen(cameras.clone()), CALM);
    let off = |count: usize| {
        let cameras = cameras.iter().cloned().enumerate();
        seen(cameras.map(|(i, camera)| Camera {
            healthy: i >= count,
            ..camera
        }))
    };
    tell(&mut world, &off(2), CALM);
    assert_eq!(keys(&world), ["camera_off/cam0", "camera_off/cam1"]);
    tell(&mut world, &off(8), CALM);
    assert_eq!(keys(&world), ["camera_off/many"]);
    // The integration says nothing any more. Its cameras are not the news then.
    tell(&mut world, &off(0), CALM);
    world.run_for(Duration::from_secs(30));
    assert_eq!(keys(&world), ["cameras_silent/cascade"]);
    // It is back, but its server is not.
    let failure = Seen {
        failure: "no server".into(),
        cameras: Vec::new(),
    };
    tell(&mut world, &failure, 10);
    assert_eq!(keys(&world), ["cameras_silent/cascade"]);
    tell(&mut world, &off(0), CALM);
    assert_eq!(keys(&world), Vec::<String>::new());
    assert_eq!(check(&world.finish()), []);
}

/// AC5, AC8 (INV-21): congestion begins and ends, loops that measure nothing are an alarm, and a field processor that is silent
/// is the only one for its loops.
#[test]
fn inv_21_loops_tell_of_congestion_and_of_their_own_failure() {
    let mut world = settled();
    let station: DeviceId = world.stations()[0].clone();
    let congestion = [format!("congestion/{station}")];
    let go = |world: &mut World, traffic, seconds| {
        world.set_traffic(&station, traffic);
        world.run_for(Duration::from_secs(seconds));
        keys(world)
    };
    let none = Vec::<String>::new();
    assert_eq!(go(&mut world, Some(SLOW), 35), congestion);
    let alarm = &standing(&world)[0];
    assert_eq!(alarm.priority(), Priority::Medium);
    assert!(alarm.place.is_some());
    // A little faster is still not over.
    assert_eq!(go(&mut world, Some(reading(15, 50, 200)), 35), congestion);
    assert_eq!(go(&mut world, Some(FREE), 35), none);
    assert_eq!(go(&mut world, Some(STANDING), 35), congestion);
    assert_eq!(go(&mut world, Some(reading(0, 0, 0)), 35), none);
    let silent = [format!("loops_silent/{station}")];
    assert_eq!(go(&mut world, None, 60), silent);
    assert_eq!(go(&mut world, Some(FREE), 35), none);

    let field = world.field_of_station(&station).unwrap();
    world.stop_field(&field);
    world.run_for(Duration::from_secs(90));
    assert_eq!(keys(&world), [format!("field_silent/{}", field.as_str())]);
    assert_eq!(check(&world.finish()), []);
}
