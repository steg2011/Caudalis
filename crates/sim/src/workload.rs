use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_control::{Changes, Incident, IncidentKind, RoadModel, fixture};
use caudalis_core::HoldTimes;
use caudalis_fp_agent::{DeviceKind, Reading};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{Deletion, Event};
use caudalis_proto::{CorridorId, DeviceId, IncidentId, Message, PlanId};

use crate::sef::busy_hour;
use crate::{
    DEADLY, Endpoint, History, LinkProfile, Mix, NodeClock, Rng, Violation, WITNESS, World,
    WorldConfig, check,
};

/// The outcome of one random run.
#[derive(Clone, Debug)]
pub struct Report {
    /// The seed that reproduces it.
    pub seed: u64,
    /// What happened.
    pub history: History,
    /// The rules it broke. Empty for a good run.
    pub violations: Vec<Violation>,
    /// The longest interruption of control, for a run that measures it.
    pub interruption: Option<Duration>,
}

/// Runs a random workload under random faults, and checks the history.
///
/// The seed decides everything: how bad the network and the clocks are, what the operators
/// ask for, and what breaks when. Several things may be broken at once. Everything is
/// repaired well before the end, by which time some node must be in control again.
pub fn run_seed(seed: u64) -> Report {
    run_seed_with(seed, None)
}

/// The same, with some machines on another release.
pub fn run_seed_with(seed: u64, mix: Option<Mix>) -> Report {
    run_on(WorldConfig::small, seed, mix)
}

/// The same on the South Eastern Freeway (spec 030).
pub fn run_sef_seed(seed: u64, mix: Option<Mix>) -> Report {
    run_on(WorldConfig::sef, seed, mix)
}

/// The same with speed signs and message signs that both field processors can drive, and with field
/// processors that are off for long (ADR 0022).
pub fn run_sharing_seed(seed: u64) -> Report {
    run_on(shared_road, seed, None)
}

fn shared_road(links: LinkProfile) -> WorldConfig {
    let networked = |id: &DeviceId| !id.as_str().starts_with("lane");
    let mut config = WorldConfig::small(links).on_the_network(networked);
    // As short beside the claim hold of a random run as the real ones are.
    config.hold = HoldTimes {
        lasts: Duration::from_secs(15),
        margin: Duration::from_secs(3),
        home_after: Duration::from_secs(8),
    };
    config
}

fn run_on(road: fn(LinkProfile) -> WorldConfig, seed: u64, mix: Option<Mix>) -> Report {
    let mut rng = Rng::new(seed);
    let links = LinkProfile {
        min_ms: 1,
        max_ms: rng.between(1, 400),
        loss: rng.between(0, 200),
        duplicate: rng.between(0, 300),
        stall: rng.between(0, 150),
        stall_ms: rng.between(0, 20_000),
    };
    let mut config = road(links);
    config.mix = mix;
    // The lease store's own traffic suffers too.
    config.wan = LinkProfile {
        min_ms: 5,
        max_ms: rng.between(5, 150),
        loss: rng.between(0, 100),
        duplicate: rng.between(0, 100),
        stall: rng.between(0, 100),
        stall_ms: rng.between(0, 5_000),
    };
    config.lan = LinkProfile {
        max_ms: rng.between(1, 30),
        loss: rng.between(0, 50),
        ..LinkProfile::steady(1)
    };
    // Short enough for a long outage to reach both within the run.
    config.algorithm_timeout = Duration::from_secs(5);
    config.claim_hold = Duration::from_secs(12);
    config.new_cabinets = rng.chance(500);
    let probes = rng.chance(250);
    if probes && config.road.canary.is_none() {
        config = config.with_canary();
    }
    let shares = !config.guests.is_empty();
    let mut world = World::new(config, rng.bits());
    let mut clock = || NodeClock {
        offset_ms: rng.between(0, 1_000) as i64 - 500,
        drift_ppm: rng.between(0, 2_000) as i64 - 1_000,
    };
    for name in world.field_names() {
        world.set_field_clock(&name, clock());
    }
    for name in SITE_NODES {
        world.set_node_clock(&name.into(), clock());
    }
    world.note(format!("{links:?}"));
    for station in world.stations() {
        let traffic = busy_hour(&station).unwrap_or_else(free_flow);
        world.set_traffic(&station, Some(traffic));
    }

    if shares {
        for _ in 0..rng.between(1, 3) {
            let begin = Duration::from_millis(rng.between(0, 60_000));
            let lasts = Duration::from_millis(rng.between(5_000, 28_000));
            world.after(begin, move |world| long_outage(world, lasts));
        }
    }

    let mut at = Duration::ZERO;
    while at < Duration::from_secs(60) {
        at += Duration::from_millis(rng.between(0, 1_500));
        world.after(at, random_step);
    }
    if probes {
        for second in 0..100 {
            for site in ["a", "b"] {
                let at = Duration::from_millis(second * 1_000 + world.rng.between(0, 999));
                world.after(at, move |world| drop(world.probe(site)));
            }
        }
    }
    world.after(Duration::from_secs(90), |world| {
        world.mend_links();
        // Whoever has not heard of a sign cannot put right what the log says of it.
        for (node, _) in crate::world::NODES {
            world.read_replica(&node.into(), false);
        }
    });
    // Long enough for every message to arrive and every command to expire.
    world.run_for(Duration::from_secs(120));
    let holder = world.holder();
    world.record_knowledge();
    let history = world.finish();
    let mut violations = check(&history);
    if holder.is_none() {
        let at = history.start + Duration::from_secs(120);
        let detail = "nobody is in control though nothing is broken".into();
        violations.push(Violation {
            rule: "no-holder",
            at,
            detail,
        });
    }
    Report {
        seed,
        history,
        violations,
        interruption: None,
    }
}

const SITE_NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];

fn random_step(world: &mut World) {
    match world.rng.between(0, 99) {
        0..=3 => site_fault(world),
        4 => replication_fault(world),
        5..=11 => {
            let fields = world.field_names();
            if let Some(field) = world.rng.pick(&fields).cloned() {
                field_fault(world, field);
            }
        }
        12..=24 => random_plan(world),
        25..=26 => {
            let site = if world.rng.chance(500) { "a" } else { "b" };
            // Refused if the site is not ready.
            let _ = world.hand_over(site);
        }
        27..=29 => close_incident(world),
        30..=34 => {
            if let Some(node) = world.controller() {
                let plans = world.active_plans(&node);
                if let Some(plan) = world.rng.pick(&plans).cloned() {
                    if world.rng.chance(400) {
                        change_plan(world, &node, plan);
                    } else {
                        // It may be a plan that is gone already.
                        let _ = world.clear_plan(&plan);
                    }
                }
            }
        }
        94..=95 => random_road(world),
        96..=99 => random_traffic(world),
        what => {
            let devices = world.devices();
            let Some((device, kind)) = world.rng.pick(&devices).cloned() else {
                return;
            };
            let value = random_value(&mut world.rng, kind);
            match what {
                35..=39 => world.set_maintenance(&device, Some(value)),
                40..=46 => world.set_maintenance(&device, None),
                47..=54 => drop(world.algorithm_command(&device, Some(value))),
                55..=58 => drop(world.algorithm_command(&device, None)),
                59..=68 => drop(world.operator_release(&device)),
                69..=71 => {
                    world.block_sign(&device, true);
                    let wait = Duration::from_millis(world.rng.between(0, 5_000));
                    world.after(wait, move |world| world.block_sign(&device, false));
                }
                72..=74 => {
                    world.set_dark(&device, true);
                    let wait = Duration::from_millis(world.rng.between(0, 20_000));
                    world.after(wait, move |world| world.set_dark(&device, false));
                }
                _ => drop(world.operator_command(&device, value)),
            }
        }
    }
}

/// Traffic as it is most of the time.
pub(crate) fn free_flow() -> Reading {
    Reading {
        vehicles: 50,
        speed_kmh: 98,
        occupancy_permille: 80,
    }
}

/// One site gets another version of the road: as it was, or without one of its message signs and
/// its stations.
fn random_road(world: &mut World) {
    let site = if world.rng.chance(500) { "a" } else { "b" };
    let version = world.rng.between(1, 4);
    let road = road_version(world.first_road(), version);
    world.assign_road(site, road);
    // Some nodes hear of it late, or lose the connection and find a server that lags behind.
    if world.rng.chance(300) {
        world.stop_replication();
    }
    for (node, _) in crate::world::NODES {
        let replica = world.rng.chance(200);
        world.read_replica(&node.into(), replica);
    }
}

/// A version of the road that differs from the first in what no speed limit depends on.
pub fn road_version(first: &RoadModel, version: u64) -> RoadModel {
    let mut road = first.clone();
    road.version = version;
    let left_out = version as usize;
    for corridor in road.corridors.values_mut().filter(|_| version > 1) {
        let signs = corridor.gantries.iter_mut().map(|g| &mut g.message);
        if let Some(sign) = signs.filter(|sign| sign.is_some()).nth(left_out - 2) {
            *sign = None;
        }
        let station = corridor.stations.keys().nth(left_out).cloned();
        station.map(|id| corridor.stations.remove(&id));
    }
    road
}

/// Traffic at one station slows down, recovers or is no longer measured.
fn random_traffic(world: &mut World) {
    let stations = world.stations();
    let Some(station) = world.rng.pick(&stations).cloned() else {
        return;
    };
    let vehicles = world.rng.between(0, 60) as u32;
    let traffic = Reading {
        vehicles,
        speed_kmh: world.rng.between(0, 130) as u32,
        occupancy_permille: world.rng.between(0, 1_000) as u32,
    };
    let working = !world.rng.chance(200);
    world.set_traffic(&station, working.then_some(traffic));
}

/// Something happens on the road, and an operator accepts whatever is proposed, up to three
/// seconds later.
fn random_plan(world: &mut World) {
    let kinds = [
        IncidentKind::Collision,
        IncidentKind::Breakdown,
        IncidentKind::Roadworks,
        IncidentKind::Congestion,
        IncidentKind::Hazard,
    ];
    // In this order, so that a seed goes on meaning what it did.
    let id = format!("i{}", world.rng.between(0, 30));
    let kind = world.rng.pick(&kinds).copied();
    let Some((corridor, position_m, lanes)) = random_place(world) else {
        return;
    };
    let incident = Incident {
        id: id.as_str().into(),
        kind: kind.unwrap_or(IncidentKind::Congestion),
        corridor,
        position_m,
        blocked_lanes: (1..=lanes).filter(|_| world.rng.chance(400)).collect(),
    };
    let Some(node) = world.controller() else {
        return;
    };
    // It may be closed already.
    if let Ok((id, _)) = world.propose(&node, incident) {
        let wait = Duration::from_millis(world.rng.between(0, 3_000));
        world.after(wait, move |world| {
            // Out of date by now, perhaps.
            let _ = world.confirm(&node, id, true);
        });
    }
}

/// An operator changes a plan in force: other lanes, another limit, or one that begins further back
/// (spec 034). Nothing is set by hand, because that may break INV-13 on purpose.
fn change_plan(world: &mut World, node: &Endpoint, plan: PlanId) {
    let Some((mut incident, lanes)) = incident_of(world, node, &plan) else {
        return;
    };
    let blocked = (1..=lanes).filter(|_| world.rng.chance(400));
    incident.blocked_lanes = blocked.collect();
    let limits = [None, Some(40), Some(60), Some(80)];
    let changes = Changes {
        incident_kmh: world.rng.pick(&limits).copied().flatten(),
        hold_m: world.rng.between(0, 2_000) as u32,
        replaces: Some(plan),
        ..Changes::default()
    };
    if let Ok((id, _)) = world.propose_changed(node, incident, changes) {
        let node = node.clone();
        let wait = Duration::from_millis(world.rng.between(0, 3_000));
        world.after(wait, move |world| {
            // Out of date by now, perhaps.
            let _ = world.confirm(&node, id, true);
        });
    }
}

/// What a plan in the log was made for, and how many lanes there are. The lanes that were blocked are
/// left out.
fn incident_of(world: &World, node: &Endpoint, plan: &PlanId) -> Option<(Incident, u8)> {
    let core = world.core(node)?;
    let logged = core.projection();
    let plans = logged.plans();
    let id = &plans.get(plan)?.incident_id;
    let (corridor, logged) = logged.incidents().find(|(_, i)| i.incident_id == *id)?;
    let incident = Incident {
        id: id.as_str().into(),
        kind: IncidentKind::Collision,
        corridor: corridor.into(),
        position_m: logged.position_m,
        blocked_lanes: BTreeSet::new(),
    };
    let corridor = core.road().corridors.get(&incident.corridor)?;
    let lanes = corridor.lanes_at(incident.position_m);
    Some((incident, lanes))
}

/// Somewhere on the first road: a corridor, a position near its signs, and how many lanes it has.
fn random_place(world: &mut World) -> Option<(CorridorId, u32, u8)> {
    let corridors = &world.first_road().corridors;
    // The small road has one, and signs at its start only.
    if corridors.contains_key(fixture::CORRIDOR) {
        let position = world.rng.between(400, 2_000) as u32;
        return Some((fixture::CORRIDOR.into(), position, 2));
    }
    let places = corridors.iter().filter_map(|(id, corridor)| {
        let at = corridor.gantries.iter().map(|gantry| gantry.position_m);
        let (first, last) = (at.clone().min()?, at.max()?);
        Some((id.clone(), first, last, corridor.clone()))
    });
    let places: Vec<_> = places.collect();
    let (id, first, last, corridor) = world.rng.pick(&places).cloned()?;
    let position = world.rng.between(first.into(), u64::from(last) + 1_000) as u32;
    Some((id, position, corridor.lanes_at(position)))
}

/// An operator at any node closes any incident that the node knows.
fn close_incident(world: &mut World) {
    let node = Endpoint::new(world.rng.pick(&SITE_NODES).copied().unwrap_or_default());
    let Some(core) = world.core(&node) else {
        return;
    };
    let live = core.projection().entities().0;
    let incidents = live.iter().filter_map(|e| e.strip_prefix("incident/"));
    let incidents: Vec<IncidentId> = incidents.map(IncidentId::new).collect();
    if let Some(incident) = world.rng.pick(&incidents).cloned() {
        // Refused unless the node is in control.
        let _ = world.close_incident(&node, &incident);
    }
}

/// Something goes wrong with a copy of the event log.
fn replication_fault(world: &mut World) {
    let node = Endpoint::new(world.rng.pick(&SITE_NODES).copied().unwrap_or_default());
    match world.rng.between(0, 5) {
        // Not an event at all, one without an entity, or one that kills whoever reads it.
        0 => world.inject(&node, vec![0xff; 9]),
        1 => world.inject(&node, Vec::new()),
        2 => world.inject(&node, deadly_event()),
        _ => {
            let duration = Duration::from_millis(world.rng.between(100, 10_000));
            world.set_log_disk_full(&node, true);
            world.after(duration, move |world| world.set_log_disk_full(&node, false));
        }
    }
}

/// The entity that a deadly event deletes.
pub(crate) const DEADLY_ENTITY: &str = "incident/deadly";

/// A well-formed event that kills the process that reads it.
pub fn deadly_event() -> Vec<u8> {
    let reason = String::from_utf8_lossy(DEADLY).into_owned();
    let event = Event {
        entity_id: DEADLY_ENTITY.into(),
        change: Some(Change::Deletion(Deletion { reason })),
        ..Event::default()
    };
    event.encode_to_vec()
}

/// Breaks one field processor for up to five seconds.
fn field_fault(world: &mut World, field: Endpoint) {
    let duration = Duration::from_millis(world.rng.between(0, 5_000));
    match world.rng.between(0, 4) {
        // Cut off from both sites, for long enough to give up on them now and then.
        4 => {
            let duration = Duration::from_millis(world.rng.between(0, 25_000));
            let sites = SITE_NODES.map(Endpoint::new).to_vec();
            cut_for(world, duration, sites, vec![field]);
        }
        0 => {
            world.stop_field(&field);
            world.after(duration, move |world| world.start_field(&field));
        }
        1 => world.crash_field_on_next_command(&field, duration),
        2 => {
            world.set_disk_full(&field, true);
            if world.rng.chance(600) {
                // It is restarted while its disk is behind.
                let (wait, field) = (duration / 2, field.clone());
                world.after(wait, move |world| {
                    world.stop_field(&field);
                    world.start_field(&field);
                });
            }
            world.after(duration, move |world| world.set_disk_full(&field, false));
        }
        _ => {
            let site = if world.rng.chance(500) {
                ["a1", "a2"]
            } else {
                ["b1", "b2"]
            };
            cut_for(
                world,
                duration,
                site.map(Endpoint::new).to_vec(),
                vec![field],
            );
        }
    }
}

/// A field processor is off, or out of reach of both sites, for long enough to lose its shared devices.
/// It is there again by the time that everything is repaired.
fn long_outage(world: &mut World, lasts: Duration) {
    let fields = world.field_names();
    let Some(field) = world.rng.pick(&fields).cloned() else {
        return;
    };
    if world.rng.chance(500) {
        world.stop_field(&field);
        world.after(lasts, move |world| world.start_field(&field));
    } else {
        let sites = SITE_NODES.map(Endpoint::new).to_vec();
        cut_for(world, lasts, sites, vec![field]);
    }
}

/// Breaks a site node, the witness or a link between them for up to ten seconds.
fn site_fault(world: &mut World) {
    let duration = Duration::from_millis(world.rng.between(100, 10_000));
    let node = Endpoint::new(world.rng.pick(&SITE_NODES).copied().unwrap_or(WITNESS));
    let site_a = ["a1", "a2"].map(Endpoint::new).to_vec();
    let site_b = ["b1", "b2"].map(Endpoint::new).to_vec();
    let witness = Endpoint::new(WITNESS);
    match world.rng.between(0, 8) {
        8 => {
            world.stop_bus(&node, true);
            world.after(duration, move |world| world.stop_bus(&node, false));
        }
        0 => crash_for(world, duration, node),
        1 => world.pause_node(&node, duration),
        2 => crash_for(world, duration, witness),
        3 => cut_for(world, duration, site_a, site_b),
        4 => cut_for(world, duration, site_a, vec![witness]),
        // One node alone, still running: the classic split-brain.
        5 => {
            let others = SITE_NODES.map(Endpoint::new).into_iter().chain([witness]);
            let others = others.filter(|other| *other != node).collect();
            cut_for(world, duration, vec![node], others);
        }
        6 => {
            let by_ms = world.rng.between(0, 6_000) as i64 - 3_000;
            world.step_clock(&node, by_ms);
        }
        _ => {
            for node in site_b {
                crash_for(world, duration, node);
            }
        }
    }
}

fn crash_for(world: &mut World, duration: Duration, node: Endpoint) {
    world.crash_node(&node);
    world.after(duration, move |world| world.start_node(&node));
}

fn cut_for(world: &mut World, duration: Duration, left: Vec<Endpoint>, right: Vec<Endpoint>) {
    world.set_cut(&left, &right, true);
    world.after(duration, move |world| world.set_cut(&left, &right, false));
}

/// A value that suits the device. One speed in twenty is one the controller has no face for.
pub(crate) fn random_value(rng: &mut Rng, kind: DeviceKind) -> OutputValue {
    let value = match kind {
        DeviceKind::Speed if rng.chance(50) => Value::SpeedKmh(55),
        DeviceKind::Speed => Value::SpeedKmh(rng.between(3, 13) as u32 * 10),
        DeviceKind::Lane if rng.chance(400) => Value::SpeedKmh(rng.between(3, 13) as u32 * 10),
        DeviceKind::Lane => {
            use LaneState::{Closed, MergeLeft, MergeRight, Open};
            let states = [Open, MergeLeft, MergeRight, Closed];
            Value::Lane(rng.pick(&states).copied().unwrap_or(Open).into())
        }
        DeviceKind::Message => Value::Text(format!("DELAY {} MIN", rng.between(1, 60))),
    };
    value.into()
}
