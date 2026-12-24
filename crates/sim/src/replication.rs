use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_core::Alarm;
use caudalis_proto::field::SourceClass;
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{Event as Logged, LogRecord};
use caudalis_proto::{EventId, Message, Timestamp};

use crate::{Endpoint, Entry, Event, History, Violation};

/// How often an event may kill the process on one node (INV-25).
const MOST_DEATHS: u32 = 3;

/// How long a returning node must wait for nodes that do not answer (INV-24), less what its
/// clock may gain and a tick.
const JOIN: Duration = Duration::from_millis(9_900);

/// How long the lease store may take to answer.
const ANSWER: Duration = Duration::from_millis(300);

type Records<'a> = BTreeMap<EventId, &'a LogRecord>;

/// What one node had, as far as the history shows.
#[derive(Default)]
struct Node<'a> {
    log: Records<'a>,
    ready: bool,
    /// When it stopped being ready, if it has not started again since.
    ready_until: Option<Timestamp>,
    /// When it last started, or began to catch up again.
    returned_at: Timestamp,
    started_at: Timestamp,
    /// How many events every other node had at that moment.
    others: BTreeMap<&'a Endpoint, Vec<EventId>>,
    /// The entities that existed when last seen, and those that have gone since the start.
    live: BTreeSet<&'a str>,
    gone: BTreeSet<&'a str>,
    damaged: bool,
    deaths: BTreeMap<EventId, u32>,
}

/// What the event log says at the end of a run, worked out from the history alone.
#[derive(Default)]
pub struct Log {
    /// The event that decides each entity. `None` for one that was deleted.
    pub entities: BTreeMap<String, Option<Logged>>,
}

/// Checks the copies of the event log (INV-22, INV-23, INV-24, INV-25).
///
/// Returns what the log says, if the run ended with every node looked at.
pub fn replication(history: &History, found: &mut Vec<Violation>) -> Option<Log> {
    let mut nodes: BTreeMap<&Endpoint, Node> = BTreeMap::new();
    let mut injected = BTreeSet::new();
    let mut other_rules = BTreeSet::new();
    let mut set_aside = BTreeSet::new();
    let mut written: Records = BTreeMap::new();
    let mut hashes = Vec::new();
    let mut commanding = BTreeMap::new();
    let mut damaged = false;
    for Entry { at, event } in &history.entries {
        let mut report = |rule, detail| {
            found.push(Violation {
                rule,
                at: *at,
                detail,
            })
        };
        match event {
            Event::NodeUp { node } => {
                let others = others(&nodes, node);
                let state = nodes.entry(node).or_default();
                *state = Node {
                    returned_at: *at,
                    started_at: *at,
                    others,
                    deaths: std::mem::take(&mut state.deaths),
                    ..Node::default()
                };
            }
            Event::NodeDown {
                node,
                killed_by: Some(event),
            } => {
                let deaths = &mut nodes.entry(node).or_default().deaths;
                let deaths = deaths.entry(*event).or_default();
                *deaths += 1;
                if *deaths > MOST_DEATHS {
                    report("INV-25", format!("{event} killed {node} {deaths} times"));
                }
            }
            Event::Injected { record } => {
                injected.insert(record.event_id());
            }
            Event::Logged { node, record } => {
                let id = record.event_id();
                if written.insert(id, record).is_some_and(|old| old != record) {
                    report("event-log", format!("there are two events {id}"));
                }
                nodes.entry(node).or_default().log.insert(id, record);
            }
            Event::Ready { node, ready: true } => {
                let started: BTreeMap<_, _> =
                    nodes.iter().map(|(n, s)| (*n, s.started_at)).collect();
                let state = nodes.entry(node).or_default();
                state.ready = true;
                // Nodes that started later may have lost what they never saved.
                let waited = at.since(state.returned_at) >= JOIN;
                let asked = state.others.iter();
                let asked = asked.filter(|(n, _)| started.get(*n) <= Some(&state.returned_at));
                for (other, log) in asked.filter(|_| !waited) {
                    if let Some(id) = log.iter().find(|id| !state.log.contains_key(id)) {
                        report(
                            "INV-24",
                            format!("{node} is ready without {id}, which {other} had"),
                        );
                    }
                }
            }
            Event::Ready { node, .. } => {
                let others = others(&nodes, node);
                let state = nodes.entry(node).or_default();
                (state.ready, state.returned_at, state.others) = (false, *at, others);
                state.ready_until = Some(*at);
            }
            Event::Authority { node, epoch, .. }
                if commanding.insert(node, *epoch) != Some(*epoch) =>
            {
                // It may have asked for the lease just before it heard of the other site.
                let asked = |until: Timestamp| at.since(until) < ANSWER;
                let ready = |n: &Node| n.ready || n.ready_until.is_some_and(asked);
                if !nodes.get(node).is_some_and(ready) {
                    report("INV-24", format!("{node} took the lease but is not ready"));
                }
            }
            Event::Damaged { node, .. } => {
                damaged = true;
                nodes.entry(node).or_default().damaged = true;
            }
            Event::Entities { node, live } => {
                let state = nodes.entry(node).or_default();
                let live: BTreeSet<&str> = live.iter().map(String::as_str).collect();
                if let Some(back) = state.gone.intersection(&live).next()
                    && !state.damaged
                {
                    report("INV-22", format!("{back} came back at {node}"));
                }
                state.gone.extend(state.live.difference(&live));
                state.live = live;
            }
            Event::Alarm { node, alarm } => match alarm {
                Alarm::EventSetAside { event, .. } => {
                    set_aside.insert(*event);
                    if !injected.contains(event) {
                        report("INV-25", format!("{node} set aside {event}, a good event"));
                    }
                }
                Alarm::ShadowMismatch { corridor, round } if !other_rules.contains(node) => {
                    report(
                        "INV-30",
                        format!("{node} differs in {corridor} at round {round}"),
                    );
                }
                Alarm::Drift { corridor } if !damaged => {
                    report("INV-23", format!("{node} differs in {corridor}"));
                }
                _ => {}
            },
            Event::OtherRules { node } => drop(other_rules.insert(node)),
            Event::Projected { node, hashes: h } => hashes.push((*at, node, h)),
            _ => {}
        }
    }

    // The rest is about the end, when every node must agree with every other.
    let (at, first, expected) = *hashes.first()?;
    let mut report = |rule, detail| found.push(Violation { rule, at, detail });
    for missing in unwritten(history, &written) {
        report("event-log", missing);
    }
    let log = &nodes.get(first)?.log;
    let mut reference = Log::default();
    let mut deciding: BTreeMap<String, (bool, bool, EventId)> = BTreeMap::new();
    for (id, record) in log.iter().filter(|(id, _)| !set_aside.contains(id)) {
        let Ok(event) = Logged::decode(record.event.clone()) else {
            report("INV-25", format!("{first} did not set aside {id}"));
            continue;
        };
        let deleted = matches!(event.change, Some(Change::Deletion(_)));
        let made_up = matches!(&event.change, Some(Change::Plan(plan)) if plan.recovered);
        let entity = event.entity_id.clone();
        let rank = (deleted, !made_up, *id);
        if deciding.get(&entity).is_none_or(|old| *old < rank) {
            deciding.insert(entity.clone(), rank);
            let event = (!deleted).then_some(event);
            reference.entities.insert(entity, event);
        }
    }
    let exists =
        |(entity, event): (&'_ String, &Option<Logged>)| event.is_some().then(|| entity.clone());
    let exist: BTreeSet<String> = reference.entities.iter().filter_map(exists).collect();
    for (_, node, hashes) in &hashes {
        let Some(state) = nodes.get(node) else {
            continue;
        };
        if state.log != *log {
            report("INV-23", format!("{node} and {first} have different logs"));
        }
        if *hashes != expected {
            report(
                "INV-23",
                format!("{node} and {first} have different hashes"),
            );
        }
        if !state.live.iter().copied().eq(exist.iter()) {
            let wrong: Vec<_> = state
                .live
                .iter()
                .copied()
                .filter(|e| !exist.contains(*e))
                .collect();
            let rule = if wrong.is_empty() { "INV-23" } else { "INV-22" };
            let live = state.live.len();
            report(
                rule,
                format!("{node} has {live} entities, {wrong:?} wrongly, not {exist:?}"),
            );
        }
    }
    Some(reference)
}

/// What operators did that is not in any node's log.
fn unwritten(history: &History, written: &Records) -> Vec<String> {
    let mut plans = BTreeSet::new();
    let mut incidents = BTreeSet::new();
    let mut overrides = Vec::new();
    let mut needed = Vec::new();
    for (id, record) in written {
        let Ok(event) = Logged::decode(record.event.clone()) else {
            continue;
        };
        match event.change {
            Some(Change::Plan(plan)) if !plan.recovered => {
                needed.push((
                    format!("incident of plan {}", plan.plan_id),
                    plan.incident_id,
                ));
                plans.insert(plan.plan_id);
            }
            Some(Change::Incident(incident)) => drop(incidents.insert(incident.incident_id)),
            Some(Change::Override(set)) => overrides.push((id.epoch, set.device_id, set.value)),
            _ => {}
        }
    }
    let mut missing = Vec::new();
    for Entry { event, .. } in &history.entries {
        match event {
            Event::Confirmed { plan, .. } if !plans.contains(plan.as_str()) => {
                missing.push(format!("plan {plan} was confirmed, but not logged"));
            }
            Event::Issued { command, .. } if command.source_class() == SourceClass::Operator => {
                let (epoch, device) = (command.epoch(), command.device_id.clone());
                let set = (epoch, device, command.value.clone());
                if set.2.is_some() && !overrides.contains(&set) {
                    missing.push(format!("override {set:?} was not logged"));
                }
            }
            _ => {}
        }
    }
    needed.retain(|(_, incident)| !incidents.contains(incident));
    missing.extend(
        needed
            .into_iter()
            .map(|(what, id)| format!("{what}, {id}, was not logged")),
    );
    missing
}

/// What every other node has now.
fn others<'a>(
    nodes: &BTreeMap<&'a Endpoint, Node<'a>>,
    node: &Endpoint,
) -> BTreeMap<&'a Endpoint, Vec<EventId>> {
    let others = nodes.iter().filter(|(other, _)| **other != node);
    others
        .map(|(other, state)| (*other, state.log.keys().copied().collect()))
        .collect()
}
