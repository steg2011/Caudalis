//! Spec 041: field processors are restarted from the operator interface.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, fixture};
use caudalis_core::{Alarm, NotInControl, OrderError, OrderState};
use caudalis_fp_agent::DeviceKind;
use caudalis_fp_manager::Listed;
use caudalis_proto::DeviceId;
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::manage::field_order::What;
use caudalis_proto::manage::{MachineReport, SwitchFeature};
use caudalis_sim::{Endpoint, Event, LinkProfile, World, WorldConfig, check};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn listed(name: &str, feature: bool, devices: &[&str]) -> Listed {
    Listed {
        name: name.into(),
        title: name.into(),
        feature,
        devices: devices.iter().map(|&d| d.into()).collect(),
    }
}

/// A corridor whose field processors all have a manager, and control has settled.
fn managed() -> World {
    let mut world = World::new(WorldConfig::corridor(LinkProfile::steady(20)), 1);
    for field in world.field_names() {
        let services = vec![
            listed("agent", false, &[]),
            listed("rta", true, &["speed1"]),
            listed("ntcip", true, &[]),
        ];
        world.install_manager(&field, services);
    }
    world.run_for(seconds(8));
    world
}

fn order(
    world: &mut World,
    node: &Endpoint,
    field: &str,
    what: What,
) -> Result<String, OrderError> {
    let field = field.into();
    let given = world.act(node, move |core, now| {
        let given = core.on_behalf_of("ann", |core| core.order_field(now, &field, what));
        (given, Vec::new())
    });
    given.unwrap()
}

fn state(world: &mut World, node: &Endpoint, field: &str) -> OrderState {
    let field = field.into();
    let state = world.act(node, move |core, now| {
        let given = core.machines().orders(&field).next().unwrap();
        (given.state(now.uptime), Vec::new())
    });
    state.unwrap()
}

fn report(world: &World, node: &Endpoint, field: &str) -> MachineReport {
    let known = world.core(node).unwrap().machines().known();
    known[field].report.clone()
}

fn all_shown(world: &World) -> BTreeMap<DeviceId, Option<OutputValue>> {
    let devices = world.devices().into_iter();
    devices
        .map(|(id, _)| (id.clone(), world.showing(id.as_str())))
        .collect()
}

/// AC1.
#[test]
fn inv_15_a_restart_from_the_interface_changes_no_sign() {
    for what in [
        What::RestartService("agent".into()),
        What::RestartMachine(true),
    ] {
        let mut world = managed();
        let node = world.controller().unwrap();
        let incident = Incident {
            id: "i1".into(),
            kind: IncidentKind::Collision,
            corridor: fixture::CORRIDOR.into(),
            position_m: 4_200,
            blocked_lanes: [3].into(),
        };
        let (id, _) = world.propose(&node, incident).unwrap();
        world.confirm(&node, id, false).unwrap();
        world.run_for(seconds(10));
        let before = all_shown(&world);

        order(&mut world, &node, "fp4", what.clone()).unwrap();
        world.run_for(seconds(1));
        assert_eq!(state(&mut world, &node, "fp4"), OrderState::Done);
        let stopped = Event::Stopped {
            field: "fp4".into(),
            crashed: false,
        };
        let entries = &world.history().entries;
        assert!(entries.iter().any(|e| e.event == stopped), "{what:?}");
        world.run_for(seconds(45));
        assert_eq!(all_shown(&world), before, "{what:?}");

        // The signs take commands again.
        let fields = WorldConfig::corridor(LinkProfile::steady(20)).fields;
        let mut signs = fields["fp4"].iter();
        let sign = signs.find(|(_, sign)| sign.kind == DeviceKind::Speed);
        let sign = sign.unwrap().0.clone();
        let fifty: OutputValue = Value::SpeedKmh(50).into();
        assert!(world.operator_command(&sign, fifty.clone()));
        world.run_for(seconds(2));
        assert_eq!(world.showing(sign.as_str()), Some(fifty));
        world.record_knowledge();
        assert_eq!(check(&world.finish()), []);
    }
}

/// AC2, over the network: every node passes the order on, and it is carried out once.
#[test]
fn an_order_that_comes_four_ways_is_carried_out_once() {
    let mut world = managed();
    let node = world.controller().unwrap();
    order(
        &mut world,
        &node,
        "fp2",
        What::RestartService("agent".into()),
    )
    .unwrap();
    world.run_for(seconds(20));
    let stops = world.history().entries.iter();
    let stops = stops.filter(|e| matches!(e.event, Event::Stopped { .. }));
    assert_eq!(stops.count(), 1);
}

/// AC2 and A5: a feature goes on and off, one that is needed stays on, and everybody hears.
#[test]
fn features_are_switched_where_they_are_wanted() {
    let mut world = managed();
    let node = world.controller().unwrap();
    let switch = |name: &str, on| {
        let name = name.to_owned();
        What::SwitchFeature(SwitchFeature { name, on })
    };
    let on = |world: &World, field: &str| {
        let services = report(world, &node, field).services.into_iter();
        let on = services.filter(|service| service.enabled);
        on.map(|service| service.name).collect::<Vec<_>>()
    };
    assert_eq!(on(&world, "fp2"), ["agent", "rta"]);
    let less = report(&world, &node, "fp2").memory_available_bytes;
    order(&mut world, &node, "fp2", switch("ntcip", true)).unwrap();
    world.run_for(seconds(1));
    assert_eq!(on(&world, "fp2"), ["agent", "rta", "ntcip"]);
    assert_eq!(on(&world, "fp3"), ["agent", "rta"]);
    assert!(report(&world, &node, "fp2").memory_available_bytes < less);
    order(&mut world, &node, "fp2", switch("rta", false)).unwrap();
    world.run_for(seconds(1));
    let refused = state(&mut world, &node, "fp2");
    assert_eq!(
        refused,
        OrderState::Refused("rta is needed by speed1".into())
    );
    // What was decided outlasts a restart of the machine.
    order(&mut world, &node, "fp2", What::RestartMachine(true)).unwrap();
    world.run_for(seconds(40));
    assert_eq!(on(&world, "fp2"), ["agent", "rta", "ntcip"]);
    let up = report(&world, &node, "fp2").up_ms.unwrap();
    assert!(up < 15_000, "{up}");
}

/// AC3 and A8: only the node in control gives orders, and only to who can hear them.
#[test]
fn orders_need_control_and_a_manager_that_is_heard() {
    let mut world = managed();
    let node = world.controller().unwrap();
    let restart = || What::RestartService("agent".into());
    let other = if node == "b1".into() { "a1" } else { "b1" };
    let refused = order(&mut world, &other.into(), "fp2", restart());
    assert_eq!(refused, Err(OrderError::NotInControl(NotInControl)));
    assert_eq!(
        order(&mut world, &node, "fp99", restart()),
        Err(OrderError::Silent)
    );
    world.stop_field(&"fp2".into());
    // It has not been missed yet, so the order leaves and nobody answers.
    order(&mut world, &node, "fp2", restart()).unwrap();
    world.run_for(seconds(10));
    assert_eq!(state(&mut world, &node, "fp2"), OrderState::Waiting);
    world.run_for(seconds(6));
    assert_eq!(state(&mut world, &node, "fp2"), OrderState::Unanswered);
    assert_eq!(
        order(&mut world, &node, "fp2", restart()),
        Err(OrderError::Silent)
    );
    // Who asked for what is told, and so gets into the audit log.
    let told = Alarm::FieldOrdered {
        field: "fp2".into(),
        operator: "ann".into(),
        what: "restart agent".into(),
    };
    let entries = &world.history().entries;
    let alarm = Event::Alarm {
        node: node.clone(),
        alarm: told,
    };
    assert!(entries.iter().any(|e| e.event == alarm));
}
