//! The road and the working of a proposal, as the API shows them (spec 032).

use caudalis_control::{
    Changes, Corridor, Gantry, Incident, Plate, Proposal, Reason, RoadModel, Side, Warning,
};
use caudalis_core::{LogStore, OrderState, STALE_AFTER, SiteCore, incident_event, order_text};
use caudalis_proto::api::{
    AdjustIncident, AdjustedSign, Cabinets, CorridorLayout, FieldLoad, LaneChange, Layout,
    Machines, Node, Nodes, ReportIncident, Road, RoadCorridor, RoadGantry, RoadJoin, RoadLaneSign,
    RoadLimit, RoadPlate, SharedDevice, Sharing, SpeedGroup, SpeedSign, WorkedSign, Working,
    road_plate,
};
use caudalis_proto::{CorridorId, DeviceId, FieldProcessorId, Now, api};

pub(crate) fn road(road: &RoadModel) -> Road {
    let corridors = road.corridors.iter();
    Road {
        version: road.version,
        corridors: corridors.map(|(id, c)| corridor(id, c)).collect(),
    }
}

fn corridor(id: &CorridorId, corridor: &Corridor) -> RoadCorridor {
    let limits = corridor.limits.iter();
    let limits = limits.map(|(at, kmh)| RoadLimit {
        position_m: *at,
        kmh: *kmh,
    });
    let mut gantries: Vec<_> = corridor.gantries.iter().flat_map(gantry).collect();
    gantries.sort_by_key(|g| g.position_m);
    let plates = corridor.static_signs.iter().map(|sign| RoadPlate {
        position_m: sign.position_m,
        shows: Some(match &sign.plate {
            Plate::Limit(kmh) => road_plate::Shows::Kmh(*kmh),
            Plate::Text(text) => road_plate::Shows::Text(text.clone()),
        }),
    });
    RoadCorridor {
        id: id.as_str().to_owned(),
        normal_kmh: corridor.normal_kmh,
        limits: limits.collect(),
        max_step_kmh: corridor.max_step_kmh,
        lanes: corridor.lanes.into(),
        max_distance_m: corridor.max_distance_m,
        gantries,
        joins: corridor.joins.as_ref().map(|join| RoadJoin {
            length_m: join.length_m,
            corridor: join.corridor.as_str().to_owned(),
            position_m: join.position_m,
        }),
        plates: plates.collect(),
    }
}

/// What [`road`] does not say (spec 036, A9).
pub(crate) fn layout(road: &RoadModel) -> Layout {
    let corridors = road.corridors.iter().map(|(id, corridor)| {
        let changes = corridor.lane_changes.iter();
        let changes = changes.map(|(at, change)| LaneChange {
            position_m: *at,
            lanes: change.lanes.into(),
            on_left: change.side == Side::Left,
        });
        let mut groups: Vec<_> = corridor.gantries.iter().filter_map(group).collect();
        groups.sort_by_key(|group| group.position_m);
        CorridorLayout {
            id: id.as_str().to_owned(),
            lane_changes: changes.collect(),
            groups,
        }
    });
    Layout {
        version: road.version,
        corridors: corridors.collect(),
        can_change_groups: false,
    }
}

fn group(gantry: &Gantry) -> Option<SpeedGroup> {
    let signs = gantry.speed.iter().map(|sign| SpeedSign {
        device_id: sign.as_str().to_owned(),
        position_m: *gantry.stands_m.get(sign).unwrap_or(&gantry.position_m),
    });
    (!gantry.speed.is_empty()).then(|| SpeedGroup {
        position_m: gantry.position_m,
        signs: signs.collect(),
        by_hand: gantry.by_hand,
    })
}

/// The signs at one place. Each further speed sign there has an entry of its own (spec 035, A4).
fn gantry(gantry: &Gantry) -> impl Iterator<Item = RoadGantry> {
    let name = |sign: Option<&DeviceId>| {
        let name = sign.map(|sign| sign.as_str().to_owned());
        name.unwrap_or_default()
    };
    let lanes = gantry.lanes.iter().map(|(lane, sign)| RoadLaneSign {
        lane: (*lane).into(),
        device_id: sign.as_str().to_owned(),
    });
    let position_m = gantry.position_m;
    let first = RoadGantry {
        position_m,
        speed: name(gantry.speed.first()),
        message: name(gantry.message.as_ref()),
        lanes: lanes.collect(),
    };
    let further = gantry.speed.iter().skip(1).map(move |sign| RoadGantry {
        position_m,
        speed: name(Some(sign)),
        ..RoadGantry::default()
    });
    std::iter::once(first).chain(further)
}

pub(crate) fn working(proposal: &Proposal) -> Working {
    let signs = proposal.working.iter().map(|worked| {
        let (reason, kmh, lane) = match worked.reason {
            Reason::AtIncident => ("at_incident", 0, 0),
            Reason::StepAbove(kmh) => ("step_above", kmh, 0),
            Reason::HeldLow => ("held_low", 0, 0),
            Reason::ClosesLane(lane) => ("closes_lane", 0, lane),
            Reason::LeavesLane(lane) => ("leaves_lane", 0, lane),
            Reason::Words => ("words", 0, 0),
            Reason::Diverts(_) => ("diverts", 0, 0),
            Reason::ByHand => ("by_hand", 0, 0),
            Reason::LeftOut => ("left_out", 0, 0),
            Reason::OutOfUse => ("out_of_use", 0, 0),
            Reason::TooFar => ("too_far", 0, 0),
            Reason::Normal(kmh) => ("normal", kmh, 0),
        };
        WorkedSign {
            device_id: worked.sign.as_str().to_owned(),
            corridor: worked.corridor.as_str().to_owned(),
            position_m: worked.position_m,
            distance_m: worked.distance_m,
            reason: reason.to_owned(),
            kmh,
            lane: lane.into(),
        }
    });
    Working {
        warnings: proposal.warnings.iter().map(warning).collect(),
        signs: signs.collect(),
    }
}

fn warning(warning: &Warning) -> api::Warning {
    let mut shown = api::Warning {
        kind: warning.kind().to_owned(),
        corridor: warning.corridor().as_str().to_owned(),
        detail: warning.to_string(),
        ..api::Warning::default()
    };
    match warning {
        Warning::NoSpeedSign {
            kmh, normal_kmh, ..
        }
        | Warning::FastRamp {
            kmh, normal_kmh, ..
        } => (shown.kmh, shown.normal_kmh) = (*kmh, *normal_kmh),
        Warning::SteepDrop {
            sign,
            kmh,
            normal_kmh,
            ..
        } => {
            (shown.kmh, shown.normal_kmh) = (*kmh, *normal_kmh);
            sign.as_str().clone_into(&mut shown.sign);
        }
        Warning::BigDrop {
            sign,
            kmh,
            before_kmh,
            ..
        } => {
            (shown.kmh, shown.normal_kmh) = (*kmh, *before_kmh);
            sign.as_str().clone_into(&mut shown.sign);
        }
        Warning::LaneLeftOpen { lane, .. }
        | Warning::LaneNotClosed { lane, .. }
        | Warning::NoMergeArrow { lane, .. } => {
            shown.lane = (*lane).into();
        }
        Warning::NoExit { .. }
        | Warning::ExitNotSigned { .. }
        | Warning::RoadNotClosed { .. }
        | Warning::RampIntoClosure { .. } => {}
    }
    shown
}

/// Every field processor that a node has heard (spec 034, A10).
pub(crate) fn cabinets<S: LogStore>(core: &SiteCore<S>, now: Now) -> Cabinets {
    let cabinets = core.live().cabinets().into_iter().map(|(id, cabinet)| {
        let ago = now.uptime.since(cabinet.heard_at);
        let devices = cabinet.devices.iter();
        api::Cabinet {
            field_processor_id: id.as_str().to_owned(),
            devices: devices.map(|d| d.as_str().to_owned()).collect(),
            heard_ms_ago: ago.as_millis() as u64,
            silent: ago >= STALE_AFTER,
            started_at_ms: cabinet.started_at_ms,
            unsaved: cabinet.unsaved,
            revision: cabinet.revision,
        }
    });
    Cabinets {
        cabinets: cabinets.collect(),
    }
}

/// What is wrong now, and what nobody has acknowledged (spec 044).
pub(crate) fn alarms<S: LogStore>(core: &SiteCore<S>, now: Now) -> api::StandingAlarms {
    let alarms = core.alarm_list().shown().into_iter();
    api::StandingAlarms {
        alarms: alarms.cloned().collect(),
        now_ms: now.wall.as_millis(),
    }
}

/// What cameras see and road loops measure (spec 045).
pub(crate) fn detectors<S: LogStore>(core: &SiteCore<S>, now: Now) -> api::Detectors {
    let (detectors, homes) = (core.detectors(), core.holders().homes());
    let sources = detectors.sources().iter().map(|(name, source)| {
        let known = source.knows(now.uptime);
        api::CameraSource {
            name: name.clone(),
            problem: if known {
                String::new()
            } else {
                source.problem(now.uptime)
            },
        }
    });
    let cameras = detectors.sources().iter().flat_map(|(name, source)| {
        let known = source.knows(now.uptime);
        source.last_known().map(move |camera| api::RoadCamera {
            camera: Some(camera.clone()),
            source: name.clone(),
            known,
        })
    });
    let corridors = core.road().corridors.iter();
    let mut loops: Vec<_> = corridors
        .flat_map(|(id, corridor)| {
            let stations = corridor.stations.iter();
            stations.map(move |(station, at)| (id, corridor, station, *at))
        })
        .map(|(id, corridor, station, position_m)| {
            let state = detectors.stations().get(station);
            let heard = state.map(|state| now.uptime.since(state.heard_at));
            api::RoadLoops {
                station_id: station.as_str().to_owned(),
                corridor: id.as_str().to_owned(),
                position_m,
                lanes: corridor.lanes_at(position_m).into(),
                field_processor_id: homes
                    .get(station)
                    .map(|field| field.as_str().to_owned())
                    .unwrap_or_default(),
                last: state.map(|state| state.last.clone()),
                heard_ms_ago: heard.map_or(0, |heard| heard.as_millis() as u64),
                silent: state.is_some_and(|state| state.silent(now.uptime)),
                congested: state.is_some_and(|state| state.congested()),
            }
        })
        .collect();
    loops.sort_by(|a, b| (&a.corridor, a.position_m).cmp(&(&b.corridor, b.position_m)));
    api::Detectors {
        sources: sources.collect(),
        cameras: cameras.collect(),
        loops,
    }
}

/// The field processors as machines, and the last orders to them (spec 041, A9).
pub(crate) fn machines<S: LogStore>(core: &SiteCore<S>, now: Now) -> Machines {
    let known = core.machines().known().iter();
    let machines = known.map(|(field, machine)| {
        let orders = core.machines().orders(field).map(|given| {
            let (state, problem) = match given.state(now.uptime) {
                OrderState::Waiting => ("waiting", String::new()),
                OrderState::Done => ("done", String::new()),
                OrderState::Refused(why) => ("refused", why),
                OrderState::Unanswered => ("unanswered", String::new()),
            };
            api::FieldOrderState {
                order_id: given.order.order_id.clone(),
                what: order_text(given.order.what.as_ref()),
                operator: given.order.operator.clone(),
                given_ms_ago: now.uptime.since(given.given_at).as_millis() as u64,
                state: state.to_owned(),
                problem,
            }
        });
        api::Machine {
            report: Some(machine.report.clone()),
            heard_ms_ago: now.uptime.since(machine.heard_at).as_millis() as u64,
            silent: machine.silent(now.uptime),
            orders: orders.collect(),
        }
    });
    Machines {
        machines: machines.collect(),
    }
}

/// Who drives what several could drive (spec 042, AC9).
pub(crate) fn sharing<S: LogStore>(core: &SiteCore<S>, now: Now) -> Sharing {
    let holders = core.holders();
    let fields = holders.askers().filter_map(|field| {
        let load = holders.load(field)?;
        let (room, shared) = holders.spare_for(now.uptime, field);
        Some(FieldLoad {
            field_processor_id: field.as_str().to_owned(),
            devices: load.devices,
            most: load.most,
            shared: u32::try_from(shared).unwrap_or(u32::MAX),
            room_elsewhere: u32::try_from(room).unwrap_or(u32::MAX),
        })
    });
    let name = |field: Option<&FieldProcessorId>| field.map_or("", |id| id.as_str()).to_owned();
    let devices = holders.shared().map(|(device, home)| SharedDevice {
        device_id: device.as_str().to_owned(),
        home: name(home),
        holder: name(holders.holder(now.uptime, device)),
    });
    Sharing {
        fields: fields.collect(),
        devices: devices.collect(),
    }
}

/// What every sign of the road is, and which field processors could drive it (spec 046).
pub(crate) fn signs<S: LogStore>(core: &SiteCore<S>, now: Now) -> api::Signs {
    let (holders, live) = (core.holders(), core.live());
    let name = |field: Option<&FieldProcessorId>| field.map_or("", |id| id.as_str()).to_owned();
    let signs = core.road().signs().map(|device| {
        let shared = holders.is_shared(device);
        let installed = holders.homes().get(device);
        let holder = if shared {
            holders.holder(now.uptime, device)
        } else {
            installed
        };
        let heard = live
            .device(device)
            .map(|_| live.silent_for(now.uptime, device));
        api::SignInfo {
            device_id: device.as_str().to_owned(),
            link: core.sign_links().get(device).map(|(_, link)| link.clone()),
            field_processor_id: name(holder),
            preferred: name(holders.preferred(device)),
            installed: name(installed),
            shared,
            moving: holders.is_moving(now.uptime, device),
            heard_ms_ago: heard.map(|ago| ago.as_millis() as u64),
        }
    });
    api::Signs {
        signs: signs.collect(),
    }
}

/// This node, and what it knows of the others (spec 034, A10).
pub(crate) fn nodes<S: LogStore>(core: &SiteCore<S>, now: Now) -> Nodes {
    let missed = core.road_source().missed.as_ref();
    let this = Node {
        node_id: core.replica().node().as_str().to_owned(),
        site_id: core.commander().lease().site().as_str().to_owned(),
        answers: true,
        heard_ms_ago: Some(0),
        ready: core.serves(now.uptime),
        complete: true,
        release: core.release().to_owned(),
        road_version: core.road().version,
        road_problem: missed.map(|(_, why)| why.clone()).unwrap_or_default(),
    };
    let others = core.replica().others().map(|other| {
        let standing = other.standing.cloned().unwrap_or_default();
        let road = standing.road.unwrap_or_default();
        let ago = |at| now.uptime.since(at).as_millis() as u64;
        Node {
            node_id: other.node.as_str().to_owned(),
            site_id: other.site.as_str().to_owned(),
            answers: false,
            heard_ms_ago: other.heard_at.map(ago),
            ready: other.ready,
            complete: other.complete,
            release: standing.release,
            road_version: road.version,
            road_problem: road.problem,
        }
    });
    let mut nodes: Vec<_> = [this].into_iter().chain(others).collect();
    nodes.sort_by(|a, b| (&a.site_id, &a.node_id).cmp(&(&b.site_id, &b.node_id)));
    Nodes { nodes }
}

/// How a plan came about, to change it again.
pub(crate) fn adjustments((incident, changes): &(Incident, Changes)) -> AdjustIncident {
    let event = incident_event(incident);
    let signs = changes.signs.iter().map(|(sign, value)| AdjustedSign {
        device_id: sign.as_str().to_owned(),
        value: value.clone(),
    });
    AdjustIncident {
        incident: Some(ReportIncident {
            incident_id: event.incident_id,
            corridor: incident.corridor.as_str().to_owned(),
            kind: event.kind,
            position_m: event.position_m,
            blocked_lanes: event.blocked_lanes,
        }),
        incident_kmh: changes.incident_kmh,
        hold_m: changes.hold_m,
        signs: signs.collect(),
        replaces: String::new(),
    }
}
