use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{CorridorId, DeviceId, IncidentId, PlanId};

use crate::adjust::by_hand;
use crate::closure::Closure;
use crate::lanes::Lanes;
use crate::{Changes, Corridor, Gantry, Reason, RoadModel, Warning, Working};

/// What has happened on the road.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IncidentKind {
    /// A collision.
    Collision,
    /// A vehicle that has stopped.
    Breakdown,
    /// Work on the road.
    Roadworks,
    /// Slow or standing traffic.
    Congestion,
    /// Something dangerous on the road, such as debris, an animal or a spill (spec 037, A10).
    Hazard,
}

/// Something that calls for a response plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Incident {
    /// Identifies it.
    pub id: IncidentId,
    /// What it is.
    pub kind: IncidentKind,
    /// The corridor it is on.
    pub corridor: CorridorId,
    /// Metres from the start of the corridor.
    pub position_m: u32,
    /// The lanes that cannot be used. Lane 1 is the leftmost.
    pub blocked_lanes: BTreeSet<u8>,
}

/// How to respond to one kind of incident.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    /// Decides between text claims. Higher wins (ADR 0006).
    pub priority: u32,
    /// The speed limit at the incident.
    pub speed_kmh: u32,
    /// The first words on a message sign. The distance follows.
    pub text: String,
}

/// The table of responses.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRules {
    /// One response per kind of incident. A kind without one gets an empty proposal.
    pub responses: BTreeMap<IncidentKind, Response>,
    /// How many message signs upstream of the incident to use.
    pub message_signs: usize,
    /// The most the limit at the incident may be if a lane is blocked (spec 032, A2).
    pub blocked_lane_kmh: u32,
    /// At how many exits before a closure to send traffic off (spec 037, A3).
    pub exits: usize,
}

impl Default for PlanRules {
    /// Placeholders, to be replaced by the road authority's own table.
    fn default() -> Self {
        let responses = [
            (IncidentKind::Collision, 40, 40, "COLLISION"),
            (IncidentKind::Breakdown, 30, 60, "BROKEN DOWN VEHICLE"),
            (IncidentKind::Roadworks, 20, 60, "ROADWORKS"),
            (IncidentKind::Congestion, 10, 80, "CONGESTION"),
            (IncidentKind::Hazard, 35, 60, "HAZARD"),
        ];
        let responses = responses.map(|(kind, priority, speed_kmh, text)| {
            let text = text.to_owned();
            let response = Response {
                priority,
                speed_kmh,
                text,
            };
            (kind, response)
        });
        Self {
            responses: responses.into(),
            message_signs: 2,
            blocked_lane_kmh: 40,
            exits: 2,
        }
    }
}

/// What each device is to show under an active plan.
pub type PlanValues = BTreeMap<DeviceId, OutputValue>;

/// Everything a proposal depends on, besides the incident (INV-17).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanState {
    /// The road.
    pub road: RoadModel,
    /// The table of responses.
    pub rules: PlanRules,
    /// The plans now in force.
    pub active: BTreeMap<PlanId, PlanValues>,
    /// Devices that cannot be relied on, for whatever reason.
    pub unavailable: BTreeSet<DeviceId>,
    /// Signs that are blank because a plan in force skipped them and none sets them (ADR 0013).
    pub blank: BTreeSet<DeviceId>,
}

/// Something the planner takes into account.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanEvent {
    /// A new version of the road model.
    Road(RoadModel),
    /// The plans now in force, replacing what was known.
    Active(BTreeMap<PlanId, PlanValues>),
    /// The devices now out of use, replacing what was known.
    Unavailable(BTreeSet<DeviceId>),
    /// The signs that are blank for a plan in force, replacing what was known.
    Blank(BTreeSet<DeviceId>),
    /// An incident to respond to.
    Incident(Incident),
    /// The same, with what an operator wants to be different (spec 034).
    Changed(Incident, Changes),
}

/// The value proposed for one device.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposed {
    /// What it is to show.
    pub value: OutputValue,
    /// How far it is from the incident.
    pub distance_m: u32,
}

/// Two merge arrows, or an arrow and a closed lane, that contradict each other.
///
/// Claims cannot settle these (ADR 0006), so the operator must.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Conflict {
    /// Two arrows point at each other, or in opposite directions on one sign.
    OpposingArrows(ConflictingSigns),
    /// An arrow points into a lane that is closed at the same gantry.
    ArrowIntoClosedLane(ConflictingSigns),
}

/// The signs in conflict.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConflictingSigns {
    /// The sign this proposal would change.
    pub sign: DeviceId,
    /// The sign it conflicts with. Can be the same one.
    pub other: DeviceId,
    /// The plan the other sign belongs to. `None` for this proposal itself.
    pub plan: Option<PlanId>,
}

/// A response for an operator to confirm. Nothing about it is worked out again later
/// (INV-18).
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    /// What it responds to.
    pub incident: Incident,
    /// The road model it was computed from.
    pub road_version: u64,
    /// The plan's priority, for text.
    pub priority: u32,
    /// What each device is to show.
    pub devices: BTreeMap<DeviceId, Proposed>,
    /// Devices that would have been used if they worked.
    pub skipped: BTreeSet<DeviceId>,
    /// Contradictions with the plans in force, or within the proposal.
    pub conflicts: Vec<Conflict>,
    /// What the road has no signs for.
    pub warnings: Vec<Warning>,
    /// Every sign that was looked at, and what came of it.
    pub working: Vec<Working>,
    /// The plans that were in force, as far as was known.
    pub active: BTreeMap<PlanId, PlanValues>,
    /// The signs that were blank for one of them.
    pub blank: BTreeSet<DeviceId>,
    /// What an operator wanted to be different.
    pub changes: Changes,
}

/// Takes one event. An incident gives exactly one proposal; nothing else gives any.
pub fn step(state: PlanState, event: PlanEvent) -> (PlanState, Vec<Proposal>) {
    match event {
        PlanEvent::Road(road) => (PlanState { road, ..state }, Vec::new()),
        PlanEvent::Active(active) => (PlanState { active, ..state }, Vec::new()),
        PlanEvent::Unavailable(unavailable) => (
            PlanState {
                unavailable,
                ..state
            },
            Vec::new(),
        ),
        PlanEvent::Blank(blank) => (PlanState { blank, ..state }, Vec::new()),
        PlanEvent::Incident(incident) => {
            let proposal = propose(&state, incident, Changes::default());
            (state, vec![proposal])
        }
        PlanEvent::Changed(incident, changes) => {
            let proposal = propose(&state, incident, changes);
            (state, vec![proposal])
        }
    }
}

fn propose(state: &PlanState, incident: Incident, changes: Changes) -> Proposal {
    let mut proposal = Proposal {
        road_version: state.road.version,
        priority: 0,
        devices: BTreeMap::new(),
        skipped: BTreeSet::new(),
        conflicts: Vec::new(),
        warnings: Vec::new(),
        working: Vec::new(),
        active: state.active.clone(),
        blank: state.blank.clone(),
        incident,
        changes,
    };
    let incident = &proposal.incident;
    let (Some(corridor), Some(response)) = (
        state.road.corridors.get(&incident.corridor),
        state.rules.responses.get(&incident.kind),
    ) else {
        return proposal;
    };
    proposal.priority = response.priority;
    let mut draft = Draft {
        unavailable: &state.unavailable,
        devices: BTreeMap::new(),
        skipped: BTreeSet::new(),
        warnings: Vec::new(),
        working: Vec::new(),
    };

    let closure = Closure::of(corridor, incident, state.rules.exits);
    let mut lanes = match &closure {
        Some(closure) => closure.lanes(incident, &state.unavailable),
        None => {
            let upstream = corridor.upstream_of(incident.position_m);
            Lanes::new(corridor, incident, &state.unavailable, &upstream, 0)
        }
    };
    let mut kmh = response.speed_kmh;
    if !incident.blocked_lanes.is_empty() {
        kmh = kmh.min(state.rules.blocked_lane_kmh);
    }
    let changes = &proposal.changes;
    let kmh = changes.incident_kmh.unwrap_or(kmh);
    // Where the limit of the incident begins at the latest (spec 033, A3, and spec 034, A1).
    let held = Some(incident.position_m.saturating_sub(changes.hold_m));
    let held = held.filter(|_| changes.hold_m > 0);
    let mut others = state.active.clone();
    others.retain(|plan, _| changes.replaces.as_ref() != Some(plan));
    let way = Way {
        seen: vec![&incident.corridor],
        corridor,
        end_m: incident.position_m,
        beyond_m: 0,
        kmh: Some(kmh),
        above: None,
        begun: false,
        first: None,
        message_signs: state.rules.message_signs,
        told: BTreeSet::new(),
        hidden: false,
    };
    let respond = Respond {
        road: &state.road,
        active: &others,
        blank: &state.blank,
        text: &response.text,
        max_distance_m: corridor.max_distance_m,
        lanes: &lanes,
        closure: closure.as_ref(),
        low_from_m: lanes.first_cross_m.into_iter().chain(held).min(),
    };
    let told = respond.upstream(way, &mut draft);
    draft.warnings.append(&mut lanes.warnings);
    if let Some(closure) = &closure {
        let corridor_id = incident.corridor.clone();
        draft.warnings.extend(match closure.last_exit() {
            // Whoever is on a ramp has left another road already.
            None if corridor.joins.is_some() => None,
            None => Some(Warning::NoExit {
                corridor: corridor_id,
            }),
            Some((at, _)) if told.contains(&at) => None,
            Some((_, exit)) => Some(Warning::ExitNotSigned {
                corridor: corridor_id,
                exit: exit.to_owned(),
            }),
        });
    }

    (proposal.devices, proposal.skipped) = (draft.devices, draft.skipped);
    (proposal.warnings, proposal.working) = (draft.warnings, draft.working);
    by_hand(state, &mut proposal);
    proposal.conflicts = conflicts(state, &proposal.devices);
    proposal
}

/// How the signs respond to an incident.
struct Respond<'a> {
    road: &'a RoadModel,
    active: &'a BTreeMap<PlanId, PlanValues>,
    blank: &'a BTreeSet<DeviceId>,
    text: &'a str,
    max_distance_m: Option<u32>,
    lanes: &'a Lanes<'a>,
    /// Where traffic leaves, if the road is closed.
    closure: Option<&'a Closure<'a>>,
    /// The limit is that of the incident from here on, on its corridor. `None` for no longer than needed.
    low_from_m: Option<u32>,
}

/// A way towards the incident, as far as it has been followed, against the direction of travel.
#[derive(Clone)]
struct Way<'a> {
    /// The corridors it has been through, the one it is on last.
    seen: Vec<&'a CorridorId>,
    corridor: &'a Corridor,
    /// Only what is before this position is on the way.
    end_m: u32,
    /// How far it is from there to the incident.
    beyond_m: u32,
    /// The limit for the next gantry. `None` once the limit is back to normal.
    kmh: Option<u32>,
    /// The limit that it is one step above. `None` if it is that of the incident.
    above: Option<u32>,
    /// Whether a sign with a speed has responded.
    begun: bool,
    /// The last one of this corridor that did, its position and its limit. Traffic meets it first.
    first: Option<(u32, &'a DeviceId, u32)>,
    /// How many more message signs to use.
    message_signs: usize,
    /// The exits at which a message sign sends traffic off.
    told: BTreeSet<u32>,
    /// Some lane sees no limit at the gantry that comes next, although a plan in force counts on that.
    hidden: bool,
}

/// The lowest limit that a plan has at a gantry.
fn limit_on(plan: &PlanValues, gantry: &Gantry) -> Option<u32> {
    let values = gantry.with_speeds().filter_map(|sign| plan.get(sign));
    let limits = values.filter_map(|value| match value.value {
        Some(Value::SpeedKmh(kmh)) => Some(kmh),
        _ => None,
    });
    limits.min()
}

impl Respond<'_> {
    /// Sets the signs of a corridor, nearest first, and those of the ramps that join it before
    /// the incident. A ramp goes on from what the signs after its end are to show. Returns the exits at which a
    /// message sign sends traffic off.
    fn upstream<'a>(&'a self, mut way: Way<'a>, draft: &mut Draft) -> BTreeSet<u32> {
        let mut ramps = self
            .road
            .ramps_onto(&way.seen, way.end_m)
            .into_iter()
            .peekable();
        for gantry in way.corridor.upstream_of(way.end_m) {
            while let Some(ramp) = ramps.next_if(|(_, at, _)| *at > gantry.position_m) {
                self.ramp(&way, ramp, draft);
            }
            self.pass(gantry, &mut way, draft);
        }
        for ramp in ramps {
            self.ramp(&way, ramp, draft);
        }
        signs_end(&way, draft);
        way.told
    }

    fn ramp<'a>(
        &'a self,
        way: &Way<'a>,
        (id, at, corridor): (&'a CorridorId, u32, &'a Corridor),
        draft: &mut Draft,
    ) {
        let beyond_m = way.beyond_m.saturating_add(way.end_m - at);
        let trapped = self.closure.filter(|_| way.seen.len() == 1);
        let trapped = trapped.is_some_and(|closure| closure.traps(at));
        if trapped && self.close_ramp(id, corridor, beyond_m, draft) {
            return;
        }
        if trapped {
            let corridor = id.clone();
            draft.warnings.push(Warning::RampIntoClosure { corridor });
        }
        // One that joins further from the incident than any sign may be has nothing to do with it.
        if !way.begun && self.max_distance_m.is_some_and(|most| beyond_m > most) {
            return;
        }
        let length_m = corridor.joins.as_ref().map_or(0, |join| join.length_m);
        let mut seen = way.seen.clone();
        seen.push(id);
        let ramp = Way {
            seen,
            corridor,
            end_m: length_m,
            beyond_m,
            first: None,
            ..way.clone()
        };
        self.upstream(ramp, draft);
        if trapped {
            // Nobody should drive there at all, so how fast does not matter.
            let fast =
                |w: &Warning| matches!(w, Warning::FastRamp { corridor, .. } if corridor == id);
            draft.warnings.retain(|warning| !fast(warning));
        }
    }

    /// Puts a cross over every lane of a ramp, at the last gantry where all signs work. Returns whether there is one.
    fn close_ramp(
        &self,
        id: &CorridorId,
        ramp: &Corridor,
        beyond_m: u32,
        draft: &mut Draft,
    ) -> bool {
        let length_m = ramp.joins.as_ref().map_or(0, |join| join.length_m);
        let mut gantries = ramp.upstream_of(length_m).into_iter();
        let gantry = gantries.find(|gantry| {
            let over = |lane| gantry.lanes.get(&lane);
            let works = |sign| !draft.unavailable.contains(sign);
            (1..=ramp.lanes_at(gantry.position_m)).all(|lane| over(lane).is_some_and(works))
        });
        let Some(gantry) = gantry else { return false };
        let place = Place {
            corridor: id,
            position_m: gantry.position_m,
            distance_m: beyond_m.saturating_add(length_m - gantry.position_m),
        };
        for (lane, sign) in &gantry.lanes {
            let cross = Value::Lane(LaneState::Closed.into());
            draft.set(&place, sign, cross, Reason::ClosesLane(*lane));
        }
        true
    }

    /// Whether traffic in every lane has a limit to read at a gantry whose signs all work. In a lane without a sign it
    /// reads those over the other lanes, and an arrow or a cross of any plan hides the limit on them (spec 033, A1).
    fn every_lane_sees_a_limit(&self, corridor: &Corridor, gantry: &Gantry) -> bool {
        let mut lanes = 1..=corridor.lanes_at(gantry.position_m);
        if !gantry.speed.is_empty() || lanes.all(|lane| gantry.lanes.contains_key(&lane)) {
            return true;
        }
        let is_lane = |value: &OutputValue| matches!(value.value, Some(Value::Lane(_)));
        gantry.lanes.values().any(|sign| {
            let here = matches!(self.lanes.signs.get(sign), Some(Some(_)));
            let mut others = self.active.values().filter_map(|plan| plan.get(sign));
            !here && !others.any(is_lane)
        })
    }

    /// The most that a sign may show for a plan in force that has nothing for it: what the plan has
    /// on other signs of the same gantry, or one step more than on the next one after it that is a step.
    fn most_for(&self, plan: &PlanValues, on: &Corridor, gantry: &Gantry) -> Option<u32> {
        limit_on(plan, gantry).or_else(|| self.most_after(plan, on, gantry))
    }

    /// The most that a sign may show for a plan in force, so that traffic can follow what the plan has further on.
    fn most_after(&self, plan: &PlanValues, on: &Corridor, gantry: &Gantry) -> Option<u32> {
        let from_m = gantry.position_m.checked_add(1)?;
        let mut most: Option<u32> = None;
        for (corridor, gantry) in self.road.gantries_from(on, from_m) {
            let Some(kmh) = limit_on(plan, gantry) else {
                continue;
            };
            // Where a sign is dark, or a lane sees no limit, it is no step, as in the plan itself.
            let whole = gantry.with_speeds().all(|sign| plan.contains_key(sign));
            let step = whole && self.every_lane_sees_a_limit(corridor, gantry);
            let kmh = kmh.saturating_add(if step { on.max_step_kmh } else { 0 });
            most = Some(most.map_or(kmh, |most| most.min(kmh)));
            if step {
                break;
            }
        }
        most
    }

    fn pass<'a>(&'a self, gantry: &'a Gantry, way: &mut Way<'a>, draft: &mut Draft) {
        let Some(corridor) = way.seen.last() else {
            return;
        };
        let place = Place {
            corridor,
            position_m: gantry.position_m,
            distance_m: way.beyond_m.saturating_add(way.end_m - gantry.position_m),
        };
        let mut speeds = Vec::new();
        for sign in gantry.with_speeds() {
            match self.lanes.signs.get(sign) {
                Some(Some((state, reason))) => {
                    draft.set(&place, sign, Value::Lane((*state).into()), *reason);
                }
                // Too far away for its arrow or cross, but the taper may still need it.
                Some(None) => {
                    draft.note(&place, sign, Reason::TooFar);
                    speeds.push(sign);
                }
                None => speeds.push(sign),
            }
        }
        if !speeds.is_empty() {
            self.speeds(gantry, &speeds, &place, way, draft);
        }
        // A gantry with nothing that shows a speed, such as a message sign alone, hides no limit. Counted as
        // one, it would send the plan up the whole road for the limits of plans in force.
        if gantry.with_speeds().next().is_some() {
            way.hidden |= !self.every_lane_sees_a_limit(way.corridor, gantry);
        }
        let Some(sign) = &gantry.message else { return };
        let closure = self.closure.filter(|_| way.seen.len() == 1);
        let exit = closure.and_then(|closure| closure.exit_after(gantry.position_m));
        if let Some(exit) = exit {
            // One before another that says the same has nothing to add.
            if !way.told.contains(&exit) {
                let text = Value::Text(format!("{} AHEAD EXIT NOW", self.text));
                if draft.set(&place, sign, text, Reason::Diverts(exit)) {
                    way.told.insert(exit);
                    way.message_signs = way.message_signs.saturating_sub(1);
                }
            }
        } else if way.message_signs > 0 {
            let closed = if self.closure.is_some() {
                " ROAD CLOSED"
            } else {
                ""
            };
            let text = format!("{} {}{closed}", self.text, distance_text(place.distance_m));
            if draft.set(&place, sign, Value::Text(text), Reason::Words) {
                way.message_signs -= 1;
            }
        }
    }
}

impl Respond<'_> {
    /// Sets the signs of a gantry that show a speed: the speed signs, and those over the lanes that
    /// are neither closed nor to be left. They all have the same, so that they are one step.
    fn speeds<'a>(
        &self,
        gantry: &Gantry,
        signs: &[&'a DeviceId],
        place: &Place,
        way: &mut Way<'a>,
        draft: &mut Draft,
    ) {
        if way.kmh.is_none() && !way.hidden {
            return;
        }
        let limit = way.corridor.normal_at(gantry.position_m);
        let kmh = way.kmh.unwrap_or(limit);
        let normal = kmh >= limit;
        // A dark sign tells the traffic in its lane nothing, whether it was to show a limit or an arrow.
        let all_work = !gantry
            .with_speeds()
            .any(|sign| draft.unavailable.contains(sign));
        // Neither does an arrow of another plan, in a lane that has no sign.
        let all_work = all_work && self.every_lane_sees_a_limit(way.corridor, gantry);
        // Those that are blank do not show the normal limit, so the plan has to give it to them.
        let dark: Vec<_> = signs
            .iter()
            .copied()
            .filter(|sign| self.blank.contains(*sign) && !draft.unavailable.contains(*sign))
            .collect();
        let low_from_m = self.low_from_m.filter(|_| way.seen.len() == 1);
        let rises = low_from_m.is_none_or(|at| gantry.position_m <= at);

        // What plans in force need here because one of their limits is hidden (spec 033, A6).
        let held = self.active.values().filter(|_| way.hidden);
        let held = held.filter_map(|v| self.most_after(v, way.corridor, gantry));
        let held = held.min().filter(|held| *held < limit);

        let most = self.max_distance_m.filter(|_| !way.begun);
        let too_far = most.is_some_and(|most| place.distance_m > most);
        if too_far && held.is_none() {
            for sign in signs {
                draft.note(place, sign, Reason::TooFar);
            }
            signs_end(way, draft);
            way.kmh = None;
            return;
        }
        // Too far for its own limit, but not for theirs.
        let kmh = if too_far {
            signs_end(way, draft);
            limit
        } else {
            kmh
        };
        if normal && dark.is_empty() && held.is_none() {
            // Where a sign does not work, the next gantry still has to slow traffic down.
            if all_work && rises {
                way.kmh = None;
            }
            if all_work {
                for sign in signs {
                    draft.note(place, sign, Reason::Normal(limit));
                }
            }
            return;
        }
        // The limit rises by one step per gantry until it is back to normal. One with a sign that does
        // not work is no step, so the taper shifts around it. It starts lower where a plan in force has
        // a limit further on, but none for one of these signs: that plan skipped it (INV-13).
        let step = way.corridor.max_step_kmh;
        let ahead = self.active.values();
        let ahead = ahead.filter(|v| signs.iter().any(|sign| !v.contains_key(*sign)));
        let ahead = ahead.filter_map(|v| self.most_for(v, way.corridor, gantry));
        let wanted = kmh.min(limit);
        let shown = ahead.chain(held).fold(wanted, u32::min);
        let reason = if shown < wanted {
            Reason::HeldLow
        } else if normal {
            Reason::Normal(limit)
        } else {
            way.above.map_or(Reason::AtIncident, Reason::StepAbove)
        };
        // At the normal limit, only the blank ones need the plan.
        let signs = if shown >= limit { &dark[..] } else { signs };
        let mut set = None;
        for sign in signs {
            if draft.set(place, sign, Value::SpeedKmh(shown), reason) {
                set = set.or(Some((gantry.position_m, *sign, shown)));
            }
        }
        if set.is_none() {
            return;
        }
        way.begun = true;
        way.hidden &= !all_work;
        way.kmh = Some(kmh.min(shown.saturating_add(step)));
        if all_work {
            way.first = set;
            way.kmh = Some(shown);
            if rises {
                (way.kmh, way.above) = (Some(shown.saturating_add(step)), Some(shown));
            }
        } else {
            way.first = way.first.or(set);
        }
    }
}

/// There are no more signs with a speed on this corridor. Warns if traffic needs one.
fn signs_end(way: &Way, draft: &mut Draft) {
    let (Some(kmh), Some(corridor)) = (way.kmh, way.seen.last()) else {
        return;
    };
    let at = way.first.map_or(way.end_m, |(at, _, _)| at);
    let normal_kmh = way.corridor.normal_at(at);
    if kmh >= normal_kmh {
        return;
    }
    let corridor = CorridorId::clone(corridor);
    draft.warnings.push(match way.first {
        Some((_, sign, kmh)) => Warning::SteepDrop {
            corridor,
            sign: sign.clone(),
            kmh,
            normal_kmh,
        },
        None if way.seen.len() == 1 => Warning::NoSpeedSign {
            corridor,
            kmh,
            normal_kmh,
        },
        None => Warning::FastRamp {
            corridor,
            kmh,
            normal_kmh,
        },
    });
}

/// Where a sign stands.
struct Place<'a> {
    corridor: &'a CorridorId,
    position_m: u32,
    distance_m: u32,
}

struct Draft<'a> {
    unavailable: &'a BTreeSet<DeviceId>,
    devices: BTreeMap<DeviceId, Proposed>,
    skipped: BTreeSet<DeviceId>,
    warnings: Vec<Warning>,
    working: Vec<Working>,
}

impl Draft<'_> {
    fn note(&mut self, place: &Place, sign: &DeviceId, reason: Reason) {
        self.working.push(Working {
            sign: sign.clone(),
            corridor: place.corridor.clone(),
            position_m: place.position_m,
            distance_m: place.distance_m,
            reason,
        });
    }

    /// Sets a sign, unless it cannot be used. Returns whether it did.
    fn set(&mut self, place: &Place, sign: &DeviceId, value: Value, reason: Reason) -> bool {
        if self.unavailable.contains(sign) {
            self.note(place, sign, Reason::OutOfUse);
            self.skipped.insert(sign.clone());
            return false;
        }
        self.note(place, sign, reason);
        let proposed = Proposed {
            value: value.into(),
            distance_m: place.distance_m,
        };
        self.devices.insert(sign.clone(), proposed);
        true
    }
}

/// Rounded to 100 m, as a driver would read it.
fn distance_text(metres: u32) -> String {
    match metres.saturating_add(50) / 100 {
        0 => "AHEAD".to_owned(),
        hundreds @ 1..10 => format!("{} M", hundreds * 100),
        hundreds => format!("{}.{} KM", hundreds / 10, hundreds % 10),
    }
}

/// One plan's claim on a lane sign. `plan` is `None` for the proposal.
struct LaneClaim<'a> {
    plan: Option<&'a PlanId>,
    sign: &'a DeviceId,
    lane: u8,
    state: LaneState,
}

fn conflicts(state: &PlanState, proposed: &BTreeMap<DeviceId, Proposed>) -> Vec<Conflict> {
    let mut found = BTreeSet::new();
    for gantry in state.road.corridors.values().flat_map(|c| &c.gantries) {
        let mut claims = Vec::new();
        for (lane, sign) in &gantry.lanes {
            let active = state.active.iter();
            let values = active
                .filter_map(|(id, values)| Some((Some(id), values.get(sign)?)))
                .chain(proposed.get(sign).map(|p| (None, &p.value)));
            for (plan, value) in values {
                if let Some(Value::Lane(state)) = value.value
                    && let Ok(state) = LaneState::try_from(state)
                {
                    claims.push(LaneClaim {
                        plan,
                        sign,
                        lane: *lane,
                        state,
                    });
                }
            }
        }
        // Claims settle a lane that is closed by any plan: no arrow shows there.
        let closed: BTreeSet<u8> = claims
            .iter()
            .filter(|c| c.state == LaneState::Closed)
            .map(|c| c.lane)
            .collect();
        for arrow in claims.iter().filter(|c| !closed.contains(&c.lane)) {
            for other in &claims {
                // One side must be new. The rest was accepted before.
                let (mine, theirs) = match (arrow.plan, other.plan) {
                    (None, _) => (arrow, other),
                    (Some(_), None) => (other, arrow),
                    (Some(_), Some(_)) => continue,
                };
                let signs = ConflictingSigns {
                    sign: mine.sign.clone(),
                    other: theirs.sign.clone(),
                    plan: theirs.plan.cloned(),
                };
                match clash(arrow, other) {
                    Some(Clash::Opposing) if !closed.contains(&other.lane) => {
                        found.insert(Conflict::OpposingArrows(signs));
                    }
                    Some(Clash::IntoClosed) => {
                        found.insert(Conflict::ArrowIntoClosedLane(signs));
                    }
                    _ => {}
                }
            }
        }
    }
    found.into_iter().collect()
}

enum Clash {
    Opposing,
    IntoClosed,
}

/// Does this arrow contradict the other claim at the same gantry?
fn clash(arrow: &LaneClaim, other: &LaneClaim) -> Option<Clash> {
    let (target, opposite) = match arrow.state {
        LaneState::MergeLeft => (arrow.lane.checked_sub(1)?, LaneState::MergeRight),
        LaneState::MergeRight => (arrow.lane.checked_add(1)?, LaneState::MergeLeft),
        _ => return None,
    };
    if other.lane == target && other.state == LaneState::Closed {
        return Some(Clash::IntoClosed);
    }
    (other.state == opposite && (other.lane == target || other.lane == arrow.lane))
        .then_some(Clash::Opposing)
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, signs) = match self {
            Self::OpposingArrows(signs) => ("opposing arrows", signs),
            Self::ArrowIntoClosedLane(signs) => ("arrow into closed lane", signs),
        };
        write!(f, "{what}: {} and {}", signs.sign, signs.other)?;
        match &signs.plan {
            Some(plan) => write!(f, " of plan {plan}"),
            None => f.write_str(" of this proposal"),
        }
    }
}

/// The form an operator can read, one device per line.
impl fmt::Display for Proposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let incident = &self.incident;
        writeln!(
            f,
            "{:?} on {} at {} m, lanes blocked {:?}",
            incident.kind, incident.corridor, incident.position_m, incident.blocked_lanes
        )?;
        writeln!(
            f,
            "road model {}, priority {}",
            self.road_version, self.priority
        )?;
        for (device, proposed) in &self.devices {
            write!(f, "{device} at {} m: ", proposed.distance_m)?;
            match &proposed.value.value {
                Some(Value::SpeedKmh(kmh)) => writeln!(f, "{kmh} km/h")?,
                Some(Value::Lane(lane)) => match LaneState::try_from(*lane) {
                    Ok(state) => writeln!(f, "{state:?}")?,
                    Err(_) => writeln!(f, "unknown lane state {lane}")?,
                },
                Some(Value::Text(text)) => writeln!(f, "{text:?}")?,
                Some(Value::Blank(_)) => writeln!(f, "blank")?,
                None => writeln!(f, "nothing")?,
            }
        }
        for device in &self.skipped {
            writeln!(f, "skipped {device}")?;
        }
        for conflict in &self.conflicts {
            writeln!(f, "conflict: {conflict}")?;
        }
        for warning in &self.warnings {
            writeln!(f, "warning: {warning}")?;
        }
        Ok(())
    }
}
