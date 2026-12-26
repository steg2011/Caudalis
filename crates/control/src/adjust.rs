//! What an operator changes in a proposal, and whether that is still safe (spec 034).

use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{CorridorId, DeviceId, PlanId};

use crate::plan::way_out;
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
            // Traffic on a ramp meets this one first after its end.
            let first = ahead.find(|g| g.position_m >= join.position_m)?;
            Some((id, onto, first))
        });
        for lane in 1..=corridor.lanes {
            for other in 1..=onto.map_or(1, |(_, onto, _)| onto.lanes) {
                let own = in_order(corridor).into_iter();
                let own = own.map(|gantry| (id, corridor, gantry, lane));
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
    let upstream = corridor.upstream_of(incident.position_m);
    let shows = |gantry: &Gantry, lane: u8| {
        let proposed = proposal.devices.get(gantry.lanes.get(&lane)?)?;
        match proposed.value.value {
            Some(Value::Lane(state)) => LaneState::try_from(state).ok(),
            _ => None,
        }
    };
    let mut warnings = Vec::new();
    for lane in 1..=corridor.lanes {
        let blocked = incident.blocked_lanes.contains(&lane);
        let crosses = upstream.iter();
        let crosses = crosses.filter(|g| shows(g, lane) == Some(LaneState::Closed));
        let first_m = crosses.map(|gantry| gantry.position_m).min();
        let arrow = first_m.is_some_and(|first_m| {
            upstream.iter().any(|gantry| {
                let arrows = [LaneState::MergeLeft, LaneState::MergeRight];
                let shown = shows(gantry, lane);
                gantry.position_m < first_m && shown.is_some_and(|s| arrows.contains(&s))
            })
        });
        let closed: BTreeSet<_> = (1..=corridor.lanes)
            .filter(|other| {
                let at = |g: &&Gantry| Some(g.position_m) == first_m;
                let closed = |g: &Gantry| shows(g, *other) == Some(LaneState::Closed);
                incident.blocked_lanes.contains(other)
                    || upstream.iter().filter(|g| at(g)).any(|g| closed(g))
            })
            .collect();
        let way_out = way_out(lane, corridor.lanes, &closed).is_some();
        let corridor = incident.corridor.clone();
        // What was said before the change may not be true any more.
        let not_closed = Warning::LaneNotClosed {
            corridor: corridor.clone(),
            lane,
        };
        if blocked && first_m.is_none() {
            let said = proposal.warnings.contains(&not_closed);
            warnings.push(match said {
                true => not_closed,
                false => Warning::LaneLeftOpen { corridor, lane },
            });
        } else if first_m.is_some() && !arrow && way_out {
            warnings.push(Warning::NoMergeArrow { corridor, lane });
        }
    }
    let about_lanes = |warning: &Warning| {
        matches!(
            warning,
            Warning::LaneNotClosed { .. } | Warning::NoMergeArrow { .. }
        )
    };
    proposal.warnings.retain(|warning| !about_lanes(warning));
    proposal.warnings.append(&mut warnings);
}
