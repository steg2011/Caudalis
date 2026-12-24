use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use caudalis_proto::field::AckResult;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, Timestamp};

use crate::{
    Endpoint, Event, History, LinkProfile, Mix, NodeClock, Report, Rng, Violation, WITNESS, World,
    WorldConfig, check,
};

/// What a scenario expects of the lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    /// It stays where it is.
    Stays,
    /// The other node of the same site takes over.
    PeerTakesOver,
    /// A node of the other site takes over.
    OtherSiteTakesOver,
}

/// A fault with a known right outcome.
pub struct Scenario {
    /// Its name on the command line.
    pub name: &'static str,
    /// Breaks something. It is told which node is in control.
    fault: fn(&mut World, &Endpoint),
    /// What must happen to the lease.
    holder: Holder,
    /// The longest control may be interrupted.
    limit: Duration,
}

/// INV-28: the longest interruption when control is moved on purpose.
const PLANNED: Duration = Duration::from_secs(1);

/// INV-26: the longest interruption that any single failure may cause.
const SINGLE_FAILURE: Duration = Duration::from_secs(5);

/// Every scenario of the suite.
pub const SCENARIOS: [Scenario; 12] = [
    Scenario {
        name: "active-node-loss",
        fault: |world, active| world.crash_node(active),
        holder: Holder::PeerTakesOver,
        limit: SINGLE_FAILURE,
    },
    Scenario {
        name: "standby-node-loss",
        fault: |world, active| world.crash_node(&peer(active)),
        holder: Holder::Stays,
        limit: SINGLE_FAILURE,
    },
    Scenario {
        name: "active-site-loss",
        fault: |world, active| crash_site(world, &site_of(active)),
        holder: Holder::OtherSiteTakesOver,
        limit: SINGLE_FAILURE,
    },
    Scenario {
        name: "standby-site-loss",
        fault: |world, active| crash_site(world, &other_site(active)),
        holder: Holder::Stays,
        limit: SINGLE_FAILURE,
    },
    Scenario {
        name: "witness-loss",
        fault: |world, _| world.crash_node(&WITNESS.into()),
        holder: Holder::Stays,
        limit: SINGLE_FAILURE,
    },
    Scenario {
        name: "inter-site-partition",
        fault: |world, active| world.set_cut(&site_of(active), &other_site(active), true),
        holder: Holder::Stays,
        limit: SINGLE_FAILURE,
    },
    // The active site cannot reach the cabinets, so commands go through the other one.
    Scenario {
        name: "active-site-field-loss",
        fault: |world, active| {
            let fields = world.field_names();
            world.set_cut(&site_of(active), &fields, true);
        },
        holder: Holder::Stays,
        limit: SINGLE_FAILURE,
    },
    // A hypervisor freezes the active node for longer than the lease lasts.
    Scenario {
        name: "active-node-freeze",
        fault: |world, active| world.pause_node(active, Duration::from_secs(6)),
        holder: Holder::PeerTakesOver,
        limit: SINGLE_FAILURE,
    },
    // Only the bus server stops. The node could renew its lease for ever, but hears nothing.
    Scenario {
        name: "active-node-bus-loss",
        fault: |world, active| world.stop_bus(active, true),
        holder: Holder::PeerTakesOver,
        limit: SINGLE_FAILURE,
    },
    // A double failure: the active site sees neither the other site nor the witness. It
    // must stop by itself. The other site still has a majority.
    Scenario {
        name: "active-site-isolated",
        fault: |world, active| {
            let mut rest = other_site(active);
            rest.push(WITNESS.into());
            world.set_cut(&site_of(active), &rest, true);
        },
        holder: Holder::OtherSiteTakesOver,
        limit: SINGLE_FAILURE,
    },
    Scenario {
        name: "planned-handover",
        fault: |world, active| hand_over(world, &other_site(active)),
        holder: Holder::OtherSiteTakesOver,
        limit: PLANNED,
    },
    // The other site has just lost its links to the active one, which cannot know yet. It
    // lacks the last events, so control must not go there.
    Scenario {
        name: "handover-called-off",
        fault: |world, active| {
            let others = other_site(active);
            world.set_cut(&site_of(active), &others, true);
            world.operator_command(&"speed1".into(), Value::SpeedKmh(70).into());
            hand_over(world, &others);
        },
        holder: Holder::Stays,
        limit: PLANNED,
    },
];

/// Runs a scenario. The seed varies the clocks, the latencies, the moment of the fault, the
/// device commanded and which member leads etcd.
///
/// An operator tries to command one sign every 50 ms throughout. Interruption is the longest
/// time between two of those commands taking effect on the road.
///
/// With a `mix`, some machines are on another release.
pub fn run_scenario(scenario: &Scenario, seed: u64, mix: Option<Mix>) -> Report {
    let mut rng = Rng::new(seed);
    let field_links = LinkProfile {
        max_ms: 40,
        ..LinkProfile::steady(5)
    };
    let mut config = WorldConfig::small(field_links);
    config.mix = mix;
    let members = ["a1", "a2", "b1", "b2", WITNESS];
    config.etcd_leader = members[(seed % 5) as usize].into();
    let mut world = World::new(config, rng.bits());
    for node in ["a1", "a2", "b1", "b2"] {
        let clock = NodeClock {
            offset_ms: rng.between(0, 400) as i64 - 200,
            drift_ppm: rng.between(0, 1_000) as i64 - 500,
        };
        world.set_node_clock(&node.into(), clock);
    }

    const PROBE: Duration = Duration::from_millis(50);
    let device: DeviceId = if rng.chance(500) {
        "speed1".into()
    } else {
        "speed2".into()
    };
    let warm = Duration::from_secs(4);
    let end = Duration::from_secs(20);
    let mut at = Duration::ZERO;
    while at < end {
        at += PROBE;
        let device = device.clone();
        world.after(at, move |world| {
            world.operator_command(&device, Value::SpeedKmh(80).into());
        });
    }

    let active = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&active);
    let fault = scenario.fault;
    let fault_after = warm + Duration::from_millis(rng.between(0, 1_000));
    world.after(fault_after, move |world| {
        if let Some(holder) = world.holder() {
            fault(world, &holder);
            *seen.borrow_mut() = Some(holder);
        }
    });
    world.run_for(end);

    let history = world.finish();
    let mut violations = check(&history);
    let mut measured = None;
    let fault_at = history.start + fault_after;
    let end_at = history.start + end;
    let mut expect = |ok: bool, rule, detail: String| {
        if !ok {
            violations.push(Violation {
                rule,
                at: fault_at,
                detail,
            });
        }
    };
    match active.take() {
        None => expect(
            false,
            "warm-up",
            "nobody was in control before the fault".into(),
        ),
        Some(active) => {
            let gap = interruption(&history, &device, fault_at, end_at);
            measured = Some(gap);
            let limit = scenario.limit;
            expect(
                gap <= limit,
                "INV-26",
                format!("control interrupted for {gap:?}"),
            );
            let successor = first_grant_after(&history, fault_at);
            let right = match (scenario.holder, &successor) {
                (Holder::Stays, successor) => successor.is_none(),
                (Holder::PeerTakesOver, Some(node)) => *node == peer(&active),
                (Holder::OtherSiteTakesOver, Some(node)) => other_site(&active).contains(node),
                (_, None) => false,
            };
            let rule = if scenario.holder == Holder::Stays {
                "INV-27"
            } else {
                "takeover"
            };
            expect(
                right,
                rule,
                format!("{active} was in control, then {successor:?}"),
            );
        }
    }
    Report {
        seed,
        history,
        violations,
        interruption: measured,
    }
}

/// The longest time between two commands taking effect, from the last one before `from`.
pub(crate) fn interruption(
    history: &History,
    device: &DeviceId,
    from: Timestamp,
    to: Timestamp,
) -> Duration {
    let applied = history
        .entries
        .iter()
        .filter_map(|entry| match &entry.event {
            Event::Decided {
                command,
                result: AckResult::Applied,
                ..
            } if command.device_id == device.as_str() => Some(entry.at),
            _ => None,
        });
    let mut last = history.start;
    let mut longest = Duration::ZERO;
    for at in applied.chain([to]) {
        if at >= from {
            longest = longest.max(at.since(last));
        }
        last = at;
    }
    longest
}

fn first_grant_after(history: &History, from: Timestamp) -> Option<Endpoint> {
    history.entries.iter().find_map(|entry| match &entry.event {
        Event::Granted { node, .. } if entry.at >= from => Some(node.clone()),
        _ => None,
    })
}

fn site_of(node: &Endpoint) -> Vec<Endpoint> {
    if node.as_str().starts_with('a') {
        vec!["a1".into(), "a2".into()]
    } else {
        vec!["b1".into(), "b2".into()]
    }
}

fn other_site(node: &Endpoint) -> Vec<Endpoint> {
    if node.as_str().starts_with('a') {
        site_of(&"b1".into())
    } else {
        site_of(&"a1".into())
    }
}

fn peer(node: &Endpoint) -> Endpoint {
    site_of(node)
        .into_iter()
        .find(|n| n != node)
        .unwrap_or_else(|| node.clone())
}

/// An operator hands control to a site. If that is refused the scenario fails, because
/// nobody else takes over.
fn hand_over(world: &mut World, site: &[Endpoint]) {
    if let Some(node) = site.first() {
        let _ = world.hand_over(&node.as_str()[..1]);
    }
}

fn crash_site(world: &mut World, site: &[Endpoint]) {
    for node in site {
        world.crash_node(node);
    }
}
