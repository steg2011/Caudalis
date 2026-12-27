//! What an operator changes in a proposal, and whether that is still safe (spec 034).

use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{CorridorId, DeviceId, PlanId};

use crate::closure::Closure;
use crate::lanes::way_out;
use crate::{Corridor, Gantry, PlanState, Proposal, Proposed, Reason, Warning, Working};

/// What an operator wants to be different from what the planner works out by itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// The limit at the incident, in place of that in the table of responses.
    pub incident_kmh: Option<u32>,
    /// That limit begins at least so many metres before the incident.
    pub hold_m: u32,
    /// Signs set by hand, which show exactly this. `None` leaves a sign out of the plan.
    pub signs: BTreeMap<DeviceId, Option<OutputValue>>,
    /// The plan that goes once this one is in force. Nothing is worked out from its limits.
    pub replaces: Option<PlanId>,
}

/// Puts what was set by hand into a finished proposal, and looks for what is wrong with it now.
pub(crate) fn by_hand(state: &PlanState, proposal: &mut Proposal) {
    if proposal.changes.signs.is_empty() {
        return;
    }
    let signs = proposal.changes.signs.clone();
    for (sign, value) in &signs {
        let known = proposal.working.iter().position(|w| w.sign == *sign);
        let place = match known {
            Some(known) => Some(proposal.working[known].clone()),
            None => place_of(state, proposal, sign),
        };
        let Some(place) = place else { continue };
        proposal.devices.remove(sign);
        proposal.skipped.remove(sign);
        let reason = match value {
            None => Reason::LeftOut,
            Some(_) if state.unavailable.contains(sign) => {
                proposal.skipped.insert(sign.clone());
                Reason::OutOfUse
            }
            Some(value) => {
                let proposed = Proposed {
                    value: value.clone(),
                    distance_m: place.distance_m,
                };
                proposal.devices.insert(sign.clone(), proposed);
                Reason::ByHand
            }
        };
        let worked = Working { reason, ..place };
        match known {
            Some(known) => proposal.working[known] = worked,
            None => proposal.working.push(worked),
        }
    }
    let drops = big_drops(state, proposal);
    let warnings = &mut proposal.warnings;
    // Those are among the drops, if they are still there.
    warnings.retain(|warning| !matches!(warning, Warning::SteepDrop { .. }));
    warnings.extend(drops);
    look_at_lanes(state, proposal);
    look_at_exit(state, proposal);
}

/// Whether a message sign still sends traffic off at the last exit before a closure. What an operator writes on one
/// that stands there is taken to say so (spec 037, AC2).
fn look_at_exit(state: &PlanState, proposal: &mut Proposal) {
    let incident = &proposal.incident;
    let Some(corridor) = state.road.corridors.get(&incident.corridor) else {
        return;
    };
    let closure = Closure::of(corridor, incident, state.rules.exits);
    let Some((closure, (at, exit))) = closure.and_then(|c| c.last_exit().map(|exit| (c, exit)))
    else {
        return;
    };
    let mut before = corridor.upstream_of(at).into_iter();
    let told = before.any(|gantry| {
        let shown = |sign| proposal.devices.contains_key(sign);
        closure.exit_after(gantry.position_m) == Some(at)
            && gantry.message.as_ref().is_some_and(shown)
    });
    let warnings = &mut proposal.warnings;
    warnings.retain(|warning| !matches!(warning, Warning::ExitNotSigned { .. }));
    if !told {
        let (corridor, exit) = (incident.corridor.clone(), exit.to_owned());
        warnings.push(Warning::ExitNotSigned { corridor, exit });
    }
}

/// Where a sign stands that the planner did not look at.
fn place_of(state: &PlanState, proposal: &Proposal, sign: &DeviceId) -> Option<Working> {
    let incident = &proposal.incident;
    let mut places = state.road.corridors.iter().flat_map(|(id, corridor)| {
        let gantries = corridor.gantries.iter();
        gantries.map(move |gantry| (id, corridor, gantry))
    });
    let (id, corridor, gantry) = places.find(|(_, _, gantry)| {
        let mut signs = gantry.with_speeds().chain(&gantry.message);
        signs.any(|other| other == sign)
    })?;
    let at = gantry.position_m;
    let distance_m = match &corridor.joins {
        _ if *id == incident.corridor => at.abs_diff(incident.position_m),
        Some(join) if join.corridor == incident.corridor => {
            let rest = join.length_m.saturating_sub(at);
            rest.saturating_add(join.position_m.abs_diff(incident.position_m))
        }
        // On another road. The distance only decides between two texts.
        _ => u32::MAX,
    };
    Some(Working {
        sign: sign.clone(),
        corridor: id.clone(),
        position_m: at,
        distance_m,
        reason: Reason::ByHand,
    })
}

/// What a sign tells the traffic under it once the proposal is in force and the plan that it
/// replaces is gone.
enum Reads {
    Limit(u32),
    /// An arrow or a cross. The lane is to be empty behind it.
    Leave,
    Nothing,
}

fn reads(state: &PlanState, proposal: &Proposal, on: &Corridor, at: u32, sign: &DeviceId) -> Reads {
    if state.unavailable.contains(sign) {
        return Reads::Nothing;
    }
    let others = state.active.iter();
    let others = others.filter(|(id, _)| proposal.changes.replaces.as_ref() != Some(*id));
    let others = others.filter_map(|(_, values)| values.get(sign));
    let mut limit = None;
    let mut known = false;
    for value in others.chain(proposal.devices.get(sign).map(|p| &p.value)) {
        known = true;
        match value.value {
            Some(Value::SpeedKmh(kmh)) => limit = Some(limit.map_or(kmh, |l: u32| l.min(kmh))),
            Some(Value::Lane(lane)) if lane != i32::from(LaneState::Open) => return Reads::Leave,
            _ => {}
        }
    }
    match limit {
        Some(kmh) => Reads::Limit(kmh),
        None if known || state.blank.contains(sign) => Reads::Nothing,
        None => Reads::Limit(on.normal_at(at)),
    }
}

/// INV-13: every sign that takes traffic down by more than the largest step, where this proposal has
/// a hand in it.
fn big_drops(state: &PlanState, proposal: &Proposal) -> Vec<Warning> {
    let mut found = BTreeMap::new();
    let touches = |sign: &DeviceId| {
        proposal.devices.contains_key(sign) || proposal.changes.signs.contains_key(sign)
    };
    for (id, corridor) in &state.road.corridors {
        let onto = corridor.joins.as_ref();
        let onto = onto.and_then(|join| {
            let (id, onto) = state.road.corridors.get_key_value(&join.corridor)?;
            let mut ahead = in_order(onto).into_iter();
            // Traffic on a ramp meets this one first after its end. One with a message sign alone
            // has no limit to come down to: that is on the next.
            let limits = |g: &&Gantry| g.with_speeds().next().is_some();
            let first = ahead.find(|g| g.position_m >= join.position_m && limits(g))?;
            Some((id, onto, first))
        });
        for (from_m, lane) in corridor.ways() {
            for other in 1..=onto.map_or(1, |(_, onto, first)| onto.lanes_at(first.position_m)) {
                let own = in_order(corridor).into_iter();
                let own = own.map(|gantry| {
                    let lane = corridor.lane_at(lane, from_m, gantry.position_m);
                    (id, corridor, gantry, lane)
                });
                let after = onto.map(|(id, onto, gantry)| (id, onto, gantry, other));
                let mut before: Option<(u32, Option<&DeviceId>)> = None;
                let mut arrived = false;
                for (id, on, gantry, lane) in own.chain(after) {
                    let normal = on.normal_at(gantry.position_m);
                    if !arrived {
                        (before, arrived) = (Some((normal, None)), true);
                    }
                    for (sign, over) in signs_for(gantry, lane) {
                        let kmh = match reads(state, proposal, on, gantry.position_m, sign) {
                            Reads::Limit(kmh) => kmh,
                            Reads::Leave if over => {
                                before = None;
                                continue;
                            }
                            Reads::Leave | Reads::Nothing => continue,
                        };
                        let from = before.replace((kmh, Some(sign)));
                        let Some((before_kmh, last)) = from else {
                            continue;
                        };
                        let steep = before_kmh > kmh.saturating_add(on.max_step_kmh);
                        if steep && kmh < normal && (touches(sign) || last.is_some_and(touches)) {
                            found.entry(sign).or_insert(Warning::BigDrop {
                                corridor: CorridorId::clone(id),
                                sign: sign.clone(),
                                kmh,
                                before_kmh,
                            });
                        }
                    }
                }
            }
        }
    }
    found.into_values().collect()
}

fn in_order(corridor: &Corridor) -> Vec<&Gantry> {
    let mut gantries: Vec<_> = corridor.gantries.iter().collect();
    gantries.sort_by_key(|gantry| gantry.position_m);
    gantries
}

/// The signs that traffic in a lane reads, and whether each stands over that lane: the speed signs and
/// the one over the lane, or those beside it if there is none.
fn signs_for(gantry: &Gantry, lane: u8) -> Vec<(&DeviceId, bool)> {
    let mut signs: Vec<_> = gantry.speed.iter().map(|sign| (sign, false)).collect();
    match gantry.lanes.get(&lane) {
        Some(sign) => signs.push((sign, true)),
        None => signs.extend(gantry.lanes.values().map(|sign| (sign, false))),
    }
    signs
}

/// Whether every blocked lane is still closed, and every lane that is closed left before.
fn look_at_lanes(state: &PlanState, proposal: &mut Proposal) {
    let incident = &proposal.incident;
    let Some(corridor) = state.road.corridors.get(&incident.corridor) else {
        return;
    };
    let end_m = incident.position_m;
    let upstream = corridor.upstream_of(end_m);
    let shows = |gantry: &Gantry, lane: u8| {
        let proposed = proposal.devices.get(gantry.lanes.get(&lane)?)?;
        match proposed.value.value {
            Some(Value::Lane(state)) => LaneState::try_from(state).ok(),
            _ => None,
        }
    };
    let closes = |gantry: &Gantry, lane: u8| shows(gantry, lane) == Some(LaneState::Closed);
    let points = |gantry: &Gantry, lane: u8| {
        let arrows = [LaneState::MergeLeft, LaneState::MergeRight];
        shows(gantry, lane).is_some_and(|shown| arrows.contains(&shown))
    };
    let mut warnings = BTreeMap::new();
    // A cross before the last exit does not close what is after it (spec 037, A5).
    let closure = Closure::of(corridor, incident, state.rules.exits);
    let never = Warning::RoadNotClosed {
        corridor: incident.corridor.clone(),
    };
    let never = proposal.warnings.contains(&never);
    for lane in &incident.blocked_lanes {
        let after = |gantry: &&&Gantry| closure.as_ref().is_none_or(|c| c.closes_at(gantry));
        let closed = upstream.iter().filter(after).any(|gantry| {
            let into = corridor.lanes_into(gantry.position_m, &[*lane].into(), end_m);
            !into.is_empty() && into.iter().all(|lane| closes(gantry, *lane))
        });
        if !closed && !never {
            // What was said before the change may not be true any more.
            let (corridor, lane) = (incident.corridor.clone(), *lane);
            let not_closed = Warning::LaneNotClosed {
                corridor: corridor.clone(),
                lane,
            };
            let said = proposal.warnings.contains(&not_closed);
            let open = Warning::LaneLeftOpen { corridor, lane };
            warnings.insert(lane, if said { not_closed } else { open });
        }
    }
    for gantry in &upstream {
        let at_m = gantry.position_m;
        let blocked = corridor.lanes_into(at_m, &incident.blocked_lanes, end_m);
        let count = corridor.lanes_at(at_m);
        let closed = (1..=count).filter(|lane| blocked.contains(lane) || closes(gantry, *lane));
        let closed: BTreeSet<_> = closed.collect();
        for lane in (1..=count).filter(|lane| closes(gantry, *lane)) {
            // Whatever traffic has met before this cross.
            let told = upstream.iter().any(|before| {
                let into = corridor.lanes_into(before.position_m, &[lane].into(), at_m);
                let told = |lane| closes(before, lane) || points(before, lane);
                before.position_m < at_m && into.into_iter().any(told)
            });
            if !told && way_out(lane, count, &closed).is_some() {
                let corridor_id = incident.corridor.clone();
                let lane = corridor.lane_at(lane, at_m, end_m);
                let warning = Warning::NoMergeArrow {
                    corridor: corridor_id,
                    lane,
                };
                warnings.entry(lane).or_insert(warning);
            }
        }
    }
    let about_lanes = |warning: &Warning| {
        matches!(
            warning,
            Warning::LaneNotClosed { .. } | Warning::NoMergeArrow { .. }
        )
    };
    proposal.warnings.retain(|warning| !about_lanes(warning));
    proposal.warnings.extend(warnings.into_values());
}
