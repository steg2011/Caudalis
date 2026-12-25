use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{CorridorId, DeviceId, IncidentId, PlanId};

use crate::{Corridor, Gantry, RoadModel};

/// What has happened on the road.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IncidentKind {
    /// A collision.
    Accident,
    /// A vehicle that has stopped.
    Breakdown,
    /// Work on the road.
    Roadworks,
    /// Slow or standing traffic.
    Queue,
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
}

impl Default for PlanRules {
    /// Placeholders, to be replaced by the road authority's own table.
    fn default() -> Self {
        let responses = [
            (IncidentKind::Accident, 40, 40, "ACCIDENT"),
            (IncidentKind::Breakdown, 30, 60, "BROKEN DOWN VEHICLE"),
            (IncidentKind::Roadworks, 20, 60, "ROADWORKS"),
            (IncidentKind::Queue, 10, 80, "QUEUE"),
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
    /// The plans that were in force, as far as was known.
    pub active: BTreeMap<PlanId, PlanValues>,
    /// The signs that were blank for one of them.
    pub blank: BTreeSet<DeviceId>,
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
            let proposal = propose(&state, incident);
            (state, vec![proposal])
        }
    }
}

fn propose(state: &PlanState, incident: Incident) -> Proposal {
    let mut proposal = Proposal {
        road_version: state.road.version,
        priority: 0,
        devices: BTreeMap::new(),
        skipped: BTreeSet::new(),
        conflicts: Vec::new(),
        active: state.active.clone(),
        blank: state.blank.clone(),
        incident,
    };
    let incident = &proposal.incident;
    let (Some(corridor), Some(response)) = (
        state.road.corridors.get(&incident.corridor),
        state.rules.responses.get(&incident.kind),
    ) else {
        return proposal;
    };
    proposal.priority = response.priority;
    let upstream = corridor.upstream_of(incident.position_m);
    let mut draft = Draft {
        unavailable: &state.unavailable,
        devices: BTreeMap::new(),
        skipped: BTreeSet::new(),
    };

    let way = Way {
        seen: vec![&incident.corridor],
        corridor,
        end_m: incident.position_m,
        beyond_m: 0,
        kmh: Some(response.speed_kmh),
        begun: false,
        message_signs: state.rules.message_signs,
    };
    let respond = Respond {
        road: &state.road,
        active: &state.active,
        blank: &state.blank,
        text: &response.text,
        max_distance_m: corridor.max_distance_m,
    };
    respond.upstream(way, &mut draft);

    // Each blocked lane is closed at the nearest working sign, and traffic is told to leave
    // it at the one before that.
    for lane in &incident.blocked_lanes {
        let arrow = way_out(*lane, corridor.lanes, &incident.blocked_lanes);
        let mut states = [Some(LaneState::Closed), arrow].into_iter().flatten();
        let mut next = states.next();
        for gantry in &upstream {
            let Some(state) = next else { break };
            let distance_m = incident.position_m - gantry.position_m;
            if let Some(sign) = gantry.lanes.get(lane)
                && draft.set(distance_m, sign, Value::Lane(state.into()))
            {
                next = states.next();
            }
        }
    }

    (proposal.devices, proposal.skipped) = (draft.devices, draft.skipped);
    proposal.conflicts = conflicts(state, &corridor.gantries, &proposal.devices);
    proposal
}

/// How the speed and message signs respond to an incident.
struct Respond<'a> {
    road: &'a RoadModel,
    active: &'a BTreeMap<PlanId, PlanValues>,
    blank: &'a BTreeSet<DeviceId>,
    text: &'a str,
    max_distance_m: Option<u32>,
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
    /// The limit for the next sign. `None` once the limit is back to normal.
    kmh: Option<u32>,
    /// Whether a speed sign has responded.
    begun: bool,
    /// How many more message signs to use.
    message_signs: usize,
}

impl Respond<'_> {
    /// Sets the signs of a corridor, nearest first, and those of the ramps that join it before
    /// the incident. A ramp goes on from what the signs after its end are to show.
    fn upstream(&self, mut way: Way, draft: &mut Draft) {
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
    }

    fn ramp(
        &self,
        way: &Way,
        (id, at, corridor): (&CorridorId, u32, &Corridor),
        draft: &mut Draft,
    ) {
        let length_m = corridor.joins.as_ref().map_or(0, |join| join.length_m);
        let mut seen = way.seen.clone();
        seen.push(id);
        let ramp = Way {
            seen,
            corridor,
            end_m: length_m,
            beyond_m: way.beyond_m.saturating_add(way.end_m - at),
            ..way.clone()
        };
        self.upstream(ramp, draft);
    }

    /// The first limit of a plan that traffic meets after a gantry.
    fn next_limit(&self, values: &PlanValues, on: &Corridor, after: &Gantry) -> Option<u32> {
        let further = self
            .road
            .speed_signs_from(on, after.position_m.checked_add(1)?);
        let mut limits =
            further
                .into_iter()
                .filter_map(|(_, sign)| match values.get(sign)?.value.as_ref()? {
                    Value::SpeedKmh(kmh) => Some(*kmh),
                    _ => None,
                });
        limits.next()
    }

    fn pass(&self, gantry: &Gantry, way: &mut Way, draft: &mut Draft) {
        let distance_m = way.beyond_m.saturating_add(way.end_m - gantry.position_m);
        if let (Some(sign), Some(kmh)) = (&gantry.speed, way.kmh) {
            let limit = way.corridor.normal_at(gantry.position_m);
            let normal = kmh >= limit;
            let works = !draft.unavailable.contains(sign);
            // One that is blank does not show its normal limit, so the plan has to give it that.
            let dark = works && self.blank.contains(sign);
            let too_far = !way.begun && self.max_distance_m.is_some_and(|most| distance_m > most);
            // The limit rises by one step per working sign until it is back to normal. A sign
            // that does not work is passed over, so the taper shifts around it. It starts lower
            // where a plan in force has a limit further on, but none for this sign: that plan
            // skipped it (INV-13).
            if too_far || normal && works && !dark {
                way.kmh = None;
            } else if !normal || dark {
                let ahead = self.active.values().filter(|v| !v.contains_key(sign));
                let ahead = ahead.filter_map(|v| self.next_limit(v, way.corridor, gantry));
                let most = ahead.map(|limit| limit.saturating_add(way.corridor.max_step_kmh));
                let limit = most.fold(kmh.min(limit), u32::min);
                if draft.set(distance_m, sign, Value::SpeedKmh(limit)) {
                    way.begun = true;
                    way.kmh = Some(limit.saturating_add(way.corridor.max_step_kmh));
                }
            }
        }
        if let Some(sign) = gantry.message.as_ref().filter(|_| way.message_signs > 0) {
            let text = format!("{} {}", self.text, distance_text(distance_m));
            if draft.set(distance_m, sign, Value::Text(text)) {
                way.message_signs -= 1;
            }
        }
    }
}

struct Draft<'a> {
    unavailable: &'a BTreeSet<DeviceId>,
    devices: BTreeMap<DeviceId, Proposed>,
    skipped: BTreeSet<DeviceId>,
}

impl Draft<'_> {
    /// Sets a sign, unless it cannot be used. Returns whether it did.
    fn set(&mut self, distance_m: u32, sign: &DeviceId, value: Value) -> bool {
        if self.unavailable.contains(sign) {
            self.skipped.insert(sign.clone());
            return false;
        }
        let proposed = Proposed {
            value: value.into(),
            distance_m,
        };
        self.devices.insert(sign.clone(), proposed);
        true
    }
}

/// The arrow towards the nearest open lane, or the one on the left if two are as near.
/// `None` if there is no open lane.
fn way_out(lane: u8, lanes: u8, blocked: &BTreeSet<u8>) -> Option<LaneState> {
    let open = (1..=lanes).filter(|other| !blocked.contains(other));
    let nearest = open.min_by_key(|other| (other.abs_diff(lane), *other))?;
    Some(if nearest < lane {
        LaneState::MergeLeft
    } else {
        LaneState::MergeRight
    })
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

fn conflicts(
    state: &PlanState,
    gantries: &[Gantry],
    proposed: &BTreeMap<DeviceId, Proposed>,
) -> Vec<Conflict> {
    let mut found = BTreeSet::new();
    for gantry in gantries {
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
        Ok(())
    }
}
