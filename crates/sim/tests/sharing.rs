//! Spec 042: a sign on the network goes to another field processor when its own fails.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, fixture};
use caudalis_core::Alarm;
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, FieldProcessorId, PlanId};
use caudalis_sim::{Endpoint, Event, LinkProfile, World, WorldConfig, check, run_sharing_seed};

const SITES: [&str; 4] = ["a1", "a2", "b1", "b2"];

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

fn config() -> WorldConfig {
    let networked = |id: &DeviceId| !id.as_str().starts_with('l');
    WorldConfig::corridor(LinkProfile::steady(20)).on_the_network(networked)
}

/// Every device has found its holder.
fn settled(config: WorldConfig) -> World {
    let mut world = World::new(config, 1);
    world.run_for(seconds(120));
    for device in networked(&world) {
        let home = home(&world, &device);
        assert!(world.drives(&home, &device), "{device} is not at home");
    }
    world
}

fn networked(world: &World) -> Vec<DeviceId> {
    let devices = world.devices().into_iter().map(|(id, _)| id);
    devices.filter(|id| !id.as_str().starts_with('l')).collect()
}

fn home(world: &World, device: &DeviceId) -> Endpoint {
    let routes = world.homes();
    Endpoint::new(routes[device].as_str())
}

fn of(world: &World, field: &Endpoint) -> Vec<DeviceId> {
    let mut devices = networked(world);
    devices.retain(|device| home(world, device) == *field);
    devices
}

/// A collision with a plan that sets signs of the field processor, some of them on the network.
fn plan(world: &mut World) -> (PlanId, Endpoint) {
    let node = world.controller().unwrap();
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m: 2_900,
        blocked_lanes: [1].into(),
    };
    let (id, proposal) = world.propose(&node, incident).unwrap();
    let signs = proposal.devices.keys();
    let on_network = signs.filter(|id| !id.as_str().starts_with('l'));
    let field = home(world, on_network.max().unwrap());
    let plan = world.confirm(&node, id, true).unwrap();
    world.run_for(seconds(5));
    (plan, field)
}

fn shown(world: &World, devices: &[DeviceId]) -> BTreeMap<DeviceId, Option<OutputValue>> {
    let shown = devices.iter();
    shown
        .map(|id| (id.clone(), world.showing(id.as_str())))
        .collect()
}

fn alarms(world: &World) -> Vec<Alarm> {
    let entries = world.history().entries.iter();
    entries
        .filter_map(|entry| match &entry.event {
            Event::Alarm { alarm, .. } => Some(alarm.clone()),
            _ => None,
        })
        .collect()
}

fn holders(world: &World, devices: &[DeviceId]) -> BTreeSet<Endpoint> {
    let fields = world.field_names().into_iter();
    fields
        .filter(|field| devices.iter().any(|device| world.drives(field, device)))
        .collect()
}

fn finish(world: World) {
    assert_eq!(check(&world.finish()), []);
}

/// AC1.
#[test]
fn inv_19_a_plan_stays_on_the_signs_of_a_field_processor_that_is_off() {
    let mut world = settled(config());
    let (plan, field) = plan(&mut world);
    let devices = of(&world, &field);
    let wired: Vec<_> = world.devices().into_iter().map(|(id, _)| id).collect();
    let wired: Vec<_> = wired
        .into_iter()
        .filter(|id| id.as_str().starts_with('l'))
        .filter(|id| world.homes()[id].as_str() == field.as_str())
        .collect();
    let before = shown(&world, &devices);
    let changes = world.history().entries.len();
    world.stop_field(&field);
    world.run_for(seconds(70));
    assert_eq!(holders(&world, &devices), [].into(), "too early");
    world.run_for(seconds(30));
    for device in &devices {
        assert_ne!(
            holders(&world, std::slice::from_ref(device)),
            [].into(),
            "{device}"
        );
    }
    assert_eq!(shown(&world, &devices), before);
    for entry in &world.history().entries[changes..] {
        if let Event::Showed { device, .. } = &entry.event {
            assert!(
                !devices.contains(device),
                "{device} changed: {}",
                entry.event
            );
        }
    }
    assert!(
        alarms(&world)
            .iter()
            .any(|a| matches!(a, Alarm::DevicesMoved { .. }))
    );
    // What is wired to it has nobody.
    assert!(!wired.is_empty() && holders(&world, &wired).is_subset(&[field.clone()].into()));
    // It takes commands, and the plan comes off.
    let sign = devices
        .iter()
        .find(|id| id.as_str().starts_with('s'))
        .unwrap();
    assert!(world.operator_command(sign, speed(30)));
    world.run_for(seconds(2));
    assert_eq!(world.showing(sign.as_str()), Some(speed(30)));
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(2));
    assert_eq!(world.showing(sign.as_str()), Some(speed(30)));
    world.operator_release(sign);
    world.run_for(seconds(2));
    let usual = world.showing(sign.as_str());
    assert!(usual.is_some() && usual != Some(speed(30)) && !usual.unwrap().is_blank());
    world.start_field(&field);
    world.run_for(seconds(20));
    world.record_knowledge();
    finish(world);
}

/// AC1: the least full comes first, and nobody gets more than it can carry.
#[test]
fn inv_08_devices_are_shared_out_by_how_full_the_others_are() {
    let mut config = config();
    config.most = config.fields.values().map(BTreeMap::len).max().unwrap() as u32 + 2;
    let mut world = settled(config);
    let first = world.field_names()[0].clone();
    let devices = of(&world, &first);
    assert!(devices.len() > 1);
    world.stop_field(&first);
    world.run_for(seconds(100));
    let each = |field: &Endpoint| devices.iter().filter(|id| world.drives(field, id)).count();
    let shares: Vec<_> = world.field_names().iter().map(each).collect();
    assert_eq!(shares.iter().sum::<usize>(), devices.len());
    assert!(shares.iter().all(|share| *share <= 2), "{shares:?}");
    finish(world);
}

/// AC6.
#[test]
fn inv_21_operators_are_told_of_devices_that_nobody_can_take() {
    let mut config = config();
    // Everybody is full with what is their own.
    config.most = 1;
    let mut world = settled(config);
    let field = world.field_names()[0].clone();
    let devices = of(&world, &field);
    let before = shown(&world, &devices);
    world.stop_field(&field);
    world.run_for(seconds(120));
    assert_eq!(holders(&world, &devices), [].into());
    assert_eq!(shown(&world, &devices), before);
    let told = alarms(&world);
    let of_all = |alarm: &&Alarm| matches!(alarm, Alarm::NoHolder { devices: d } if d.len() == devices.len());
    assert_eq!(told.iter().filter(of_all).count(), 1, "{told:?}");
    world.start_field(&field);
    world.run_for(seconds(20));
    assert_eq!(holders(&world, &devices), [field].into());
}

/// AC3.
#[test]
fn inv_18_devices_go_home_once_no_plan_is_on_them() {
    let mut world = settled(config());
    let (plan, field) = plan(&mut world);
    let devices = of(&world, &field);
    world.stop_field(&field);
    world.run_for(seconds(100));
    world.start_field(&field);
    world.run_for(seconds(290));
    let guests = holders(&world, &devices);
    assert!(!guests.contains(&field), "before the five minutes are over");
    world.run_for(seconds(60));
    let node = world.controller().unwrap();
    let on = world.core(&node).unwrap().live().devices_of(&plan);
    let planned: Vec<_> = devices
        .iter()
        .filter(|id| on.contains(*id))
        .cloned()
        .collect();
    assert!(!planned.is_empty() && !holders(&world, &planned).contains(&field));
    let before = shown(&world, &devices);
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(30));
    assert_eq!(holders(&world, &devices), [field].into());
    assert_eq!(before.len(), devices.len());
    world.record_knowledge();
    finish(world);
}

/// AC4.
#[test]
fn inv_16_signs_go_blank_with_both_sites_lost_and_come_back_with_them() {
    let mut world = settled(config());
    let sites = SITES.map(Endpoint::new);
    let fields = world.field_names();
    let devices = networked(&world);
    let before = shown(&world, &devices);
    world.set_cut(&sites, &fields, true);
    world.run_for(seconds(70));
    assert!(
        shown(&world, &devices)
            .values()
            .flatten()
            .all(OutputValue::is_blank)
    );
    assert_ne!(holders(&world, &devices), [].into());
    world.run_for(seconds(20));
    assert_eq!(holders(&world, &devices), [].into());
    world.set_cut(&sites, &fields, false);
    world.run_for(seconds(110));
    assert_eq!(shown(&world, &devices), before);
    world.record_knowledge();
    finish(world);
}

/// AC4: one that is cut off lets go in time, though it knows of nothing.
#[test]
fn inv_16_a_field_processor_that_is_cut_off_leaves_its_signs_to_another() {
    let mut world = settled(config());
    let (_, field) = plan(&mut world);
    let devices = of(&world, &field);
    let before = shown(&world, &devices);
    world.set_cut(
        &SITES.map(Endpoint::new),
        std::slice::from_ref(&field),
        true,
    );
    world.run_for(seconds(120));
    assert_eq!(shown(&world, &devices), before);
    assert!(!holders(&world, &devices).contains(&field));
    world.set_cut(
        &SITES.map(Endpoint::new),
        std::slice::from_ref(&field),
        false,
    );
    world.run_for(seconds(30));
    // The plan is on them, so they stay.
    assert!(!holders(&world, &devices).is_empty());
    world.record_knowledge();
    finish(world);
}

/// AC5.
#[test]
fn inv_15_neither_a_restart_nor_a_takeover_moves_or_changes_anything() {
    let mut world = settled(config());
    let (_, field) = plan(&mut world);
    let devices = networked(&world);
    let before = shown(&world, &devices);
    let from = world.history().entries.len();
    world.stop_field(&field);
    world.run_for(seconds(5));
    world.start_field(&field);
    world.run_for(seconds(5));
    let node = world.controller().unwrap();
    world.crash_node(&node);
    world.run_for(seconds(200));
    world.start_node(&node);
    world.run_for(seconds(30));
    assert_eq!(shown(&world, &devices), before);
    for device in &devices {
        assert!(
            world.drives(&home(&world, device), device),
            "{device} moved"
        );
    }
    let changed = world.history().entries[from..].iter();
    let changed = changed.filter(|entry| matches!(entry.event, Event::Showed { .. }));
    assert_eq!(changed.count(), 0);
    world.record_knowledge();
    finish(world);
}

/// AC4, AC5: control changes while a field processor is off. The new node does not know what the last one
/// gave away, so it waits.
#[test]
fn inv_05_a_takeover_in_the_middle_of_a_failover_gives_no_device_to_two() {
    for wait in [0, 50, 85, 92, 100] {
        let mut world = settled(config());
        let field = world.field_names()[1].clone();
        let devices = of(&world, &field);
        world.stop_field(&field);
        world.run_for(seconds(wait));
        let node = world.controller().unwrap();
        world.crash_node(&node);
        world.run_for(seconds(120));
        for device in &devices {
            assert_ne!(
                holders(&world, std::slice::from_ref(device)),
                [].into(),
                "{device}"
            );
        }
        world.start_field(&field);
        world.run_for(seconds(30));
        world.record_knowledge();
        finish(world);
    }
}

/// A sign in the hands of somebody at the cabinet does not move.
#[test]
fn inv_12_a_sign_in_local_maintenance_does_not_move() {
    let mut world = settled(config());
    let field = world.field_names()[1].clone();
    let sign = of(&world, &field)[0].clone();
    world.set_maintenance(&sign, Some(OutputValue::blank()));
    world.run_for(seconds(6));
    world.stop_field(&field);
    world.run_for(seconds(130));
    assert_eq!(holders(&world, std::slice::from_ref(&sign)), [].into());
    world.start_field(&field);
    world.run_for(seconds(10));
    assert!(world.drives(&field, &sign));
    finish(world);
}

/// AC2.
#[test]
fn inv_05_06_nobody_shares_a_sign_whatever_breaks() {
    for seed in 0..60 {
        let report = run_sharing_seed(seed);
        assert_eq!(report.violations, [], "seed {seed}");
    }
}

/// Has an administrator move devices. Returns those that were refused.
fn place(world: &mut World, devices: &[DeviceId], to: Option<&Endpoint>) -> BTreeSet<DeviceId> {
    let node = world.controller().unwrap();
    let to = to.map(|to| FieldProcessorId::new(to.as_str()));
    let devices: BTreeSet<_> = devices.iter().cloned().collect();
    let placed = world.act(&node, |core, now| {
        (core.place_devices(now, &devices, to.as_ref()), Vec::new())
    });
    placed.unwrap().unwrap().refused.into_keys().collect()
}

/// Spec 046, AC2.
#[test]
fn inv_18_an_administrator_moves_signs_with_a_plan_on_them() {
    let mut world = settled(config());
    let (_, field) = plan(&mut world);
    let devices = of(&world, &field);
    let other = world
        .field_names()
        .into_iter()
        .find(|f| *f != field)
        .unwrap();
    let before = shown(&world, &devices);
    let changes = world.history().entries.len();
    let wired: Vec<_> = world
        .homes()
        .keys()
        .filter(|id| id.as_str().starts_with('l'))
        .cloned()
        .collect();
    assert_eq!(
        place(&mut world, &wired[..1], Some(&other)),
        wired[..1].iter().cloned().collect()
    );
    assert_eq!(place(&mut world, &devices, Some(&other)), [].into());
    world.run_for(seconds(15));
    assert_eq!(holders(&world, &devices), [other.clone()].into());
    // Another site has control now. It knows what was chosen from the log.
    let site = if world.controller().unwrap().as_str().starts_with('a') {
        "b"
    } else {
        "a"
    };
    world.hand_over(site).unwrap();
    world.run_for(seconds(400));
    assert_eq!(holders(&world, &devices), [other.clone()].into());
    // They leave it when it fails, and come back to it, and not to the one of the installation.
    world.stop_field(&other);
    world.run_for(seconds(100));
    let guests = holders(&world, &devices);
    assert!(!guests.is_empty() && !guests.contains(&other));
    assert_eq!(shown(&world, &devices), before);
    let showed = world.history().entries[changes..].iter().filter(
        |entry| matches!(&entry.event, Event::Showed { device, .. } if devices.contains(device)),
    );
    assert_eq!(showed.count(), 0, "a sign changed");
    let plan = world.active_plans(&world.controller().unwrap())[0].clone();
    world.start_field(&other);
    world.run_for(seconds(10));
    world.clear_plan(&plan).unwrap();
    world.run_for(seconds(330));
    assert_eq!(holders(&world, &devices), [other].into());
    // Back to where the installation has them.
    assert_eq!(place(&mut world, &devices, None), [].into());
    world.run_for(seconds(15));
    assert_eq!(holders(&world, &devices), [field].into());
    world.record_knowledge();
    finish(world);
}

/// Spec 046, AC4.
#[test]
fn inv_08_a_sign_goes_to_a_field_processor_that_can_reach_it() {
    let mut world = settled(config());
    let field = world.field_names()[0].clone();
    let mut devices = of(&world, &field).into_iter();
    let device = devices.find(|id| id.as_str().starts_with('s')).unwrap();
    let one = std::slice::from_ref(&device);
    world.cut_off_sign(&field, &device, true);
    world.run_for(seconds(60));
    let now = holders(&world, one);
    assert!(now.len() == 1 && !now.contains(&field), "{now:?}");
    // It takes commands there, and does not go back to be lost again.
    assert!(world.operator_command(&device, speed(30)));
    world.run_for(seconds(2));
    assert_eq!(world.showing(device.as_str()), Some(speed(30)));
    world.operator_release(&device);
    world.run_for(seconds(600));
    assert_eq!(holders(&world, one), now);
    // Unless an administrator says so.
    world.cut_off_sign(&field, &device, false);
    assert_eq!(place(&mut world, one, None), [].into());
    world.run_for(seconds(15));
    assert_eq!(holders(&world, one), [field].into());

    // One that nobody can reach stays with its own.
    for other in world.field_names() {
        world.cut_off_sign(&other, &device, true);
    }
    world.run_for(seconds(300));
    let there = home(&world, &device);
    let last = holders(&world, one);
    assert_eq!(last, [there].into());
    world.run_for(seconds(300));
    assert_eq!(holders(&world, one), last);
}
