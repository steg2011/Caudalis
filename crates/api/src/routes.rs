use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ws::{CloseFrame, Message as Frame, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{FromRequest, FromRequestParts, Path, Request, State};
use axum::http::header::{AUTHORIZATION, CONNECTION, CONTENT_TYPE};
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter, on};
use caudalis_control::{Changes, Conflict, ConflictingSigns, Incident, IncidentKind, Proposal};
use caudalis_core::{
    ClearError, CommandError, CommandId, CommandStatus, ConfirmError, Dispatch, HandoverError,
    LogStore, NotInControl, OrderError, ProbeError, ProposalId, ProposeError, SiteCore,
    incident_event,
};
use caudalis_host::{random, token};
use caudalis_node::NodeEvent;
use caudalis_proto::field::OutputValue;
use caudalis_proto::log::Overridden;
use caudalis_proto::manage::field_order::What;
use caudalis_proto::{
    DeviceId, FNV_OFFSET, FieldProcessorId, IncidentId, Now, PlanId, SiteId, api, fnv, log,
};
use prost::{Message, Name};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::{info, warn};

use crate::server::{App, GroupChange, Site};
use crate::visitors::Visitor;
use crate::{Operator, Role, from_json, show, to_json};

/// The largest request body.
const LARGEST: usize = 16 * 1024;
/// The longest reason for overriding the gate, or the warnings of a proposal.
const LONGEST_REASON: usize = 500;
/// How long a request may take, from its head to the answer.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a request to the core may wait there. After that it is not carried out any more: its
/// sender has given up, or soon will, and may do something else.
const LATE: Duration = Duration::from_secs(2);
/// How many may watch at once.
const WATCHERS: usize = 256;
/// How often to see whether a watcher is still there, and when to give it up.
const PING: Duration = Duration::from_secs(10);
const GONE: Duration = Duration::from_secs(30);
/// The one route that a node serves that is not ready (INV-24).
const STATUS: &str = "/v1/status";

type Handler<S> = MethodRouter<Shared<S>>;

/// What every handler gets.
struct Shared<S> {
    app: Arc<App<S>>,
    watchers: Arc<Semaphore>,
}

impl<S> Clone for Shared<S> {
    fn clone(&self) -> Self {
        Self {
            app: self.app.clone(),
            watchers: self.watchers.clone(),
        }
    }
}

/// Every route there is, and who may use it.
fn routes<S: Site>() -> Vec<(Method, &'static str, Role, Handler<S>)> {
    use Role::{Administrator, Operator, Probe, Supervisor, Viewer};
    vec![
        (Method::GET, STATUS, Viewer, on(MethodFilter::GET, status)),
        (Method::GET, "/v1/view", Viewer, on(MethodFilter::GET, view)),
        (
            Method::GET,
            "/v1/watch",
            Viewer,
            on(MethodFilter::GET, watch),
        ),
        (
            Method::GET,
            "/v1/devices/{device}/commands/{epoch}/{sequence}",
            Viewer,
            on(MethodFilter::GET, command_state),
        ),
        (
            Method::POST,
            "/v1/probe",
            Probe,
            on(MethodFilter::POST, probe),
        ),
        (
            Method::POST,
            "/v1/incidents",
            Operator,
            on(MethodFilter::POST, report_incident),
        ),
        (
            Method::DELETE,
            "/v1/incidents/{incident}",
            Operator,
            on(MethodFilter::DELETE, close_incident),
        ),
        (
            Method::POST,
            "/v1/proposals/{proposal}/confirm",
            Operator,
            on(MethodFilter::POST, confirm),
        ),
        (
            Method::POST,
            "/v1/proposals/{proposal}/override",
            Operator,
            on(MethodFilter::POST, confirm_anyway),
        ),
        (
            Method::GET,
            "/v1/proposals/{proposal}/working",
            Viewer,
            on(MethodFilter::GET, working),
        ),
        (Method::GET, "/v1/road", Viewer, on(MethodFilter::GET, road)),
        (
            Method::GET,
            "/v1/layout",
            Viewer,
            on(MethodFilter::GET, layout),
        ),
        (
            Method::PUT,
            "/v1/groups",
            Administrator,
            on(MethodFilter::PUT, change_group),
        ),
        (
            Method::GET,
            "/v1/cabinets",
            Viewer,
            on(MethodFilter::GET, cabinets),
        ),
        (
            Method::GET,
            "/v1/alarms",
            Viewer,
            on(MethodFilter::GET, alarms),
        ),
        (
            Method::POST,
            "/v1/alarms/acknowledge",
            Operator,
            on(MethodFilter::POST, acknowledge),
        ),
        (
            Method::GET,
            "/v1/detectors",
            Viewer,
            on(MethodFilter::GET, detectors),
        ),
        (
            Method::GET,
            "/v1/machines",
            Viewer,
            on(MethodFilter::GET, machines),
        ),
        (
            Method::GET,
            "/v1/sharing",
            Viewer,
            on(MethodFilter::GET, sharing),
        ),
        (
            Method::GET,
            "/v1/signs",
            Viewer,
            on(MethodFilter::GET, signs),
        ),
        (
            Method::PUT,
            "/v1/signs/placement",
            Administrator,
            on(MethodFilter::PUT, place_signs),
        ),
        (
            Method::POST,
            "/v1/cabinets/{field}/orders",
            Administrator,
            on(MethodFilter::POST, order_field),
        ),
        (
            Method::GET,
            "/v1/nodes",
            Viewer,
            on(MethodFilter::GET, nodes),
        ),
        (
            Method::POST,
            "/v1/adjustments",
            Operator,
            on(MethodFilter::POST, adjust),
        ),
        (
            Method::GET,
            "/v1/plans/{plan}/adjustments",
            Viewer,
            on(MethodFilter::GET, adjustments),
        ),
        (
            Method::DELETE,
            "/v1/plans/{plan}",
            Operator,
            on(MethodFilter::DELETE, clear_plan),
        ),
        (
            Method::PUT,
            "/v1/devices/{device}/override",
            Operator,
            on(MethodFilter::PUT, set_override),
        ),
        (
            Method::DELETE,
            "/v1/devices/{device}/override",
            Operator,
            on(MethodFilter::DELETE, release_override),
        ),
        (
            Method::POST,
            "/v1/handover",
            Supervisor,
            on(MethodFilter::POST, hand_over),
        ),
    ]
}

/// Method, path and least role of every route.
pub fn route_list() -> Vec<(Method, &'static str, Role)> {
    let routes = routes::<caudalis_node::NodeHandle>().into_iter();
    routes
        .map(|(method, path, role, _)| (method, path, role))
        .collect()
}

pub(crate) fn router<S: Site>(app: Arc<App<S>>) -> Router {
    let shared = Shared {
        app,
        watchers: Arc::new(Semaphore::new(WATCHERS)),
    };
    let mut router = Router::new();
    for (_, path, role, handler) in routes::<S>() {
        let may = from_fn(move |request: Request, next: Next| async move {
            match request.extensions().get::<Operator>() {
                Some(operator) if operator.role >= role => next.run(request).await,
                _ => Failure::new(StatusCode::FORBIDDEN, "forbidden", "not with this role")
                    .into_response(),
            }
        });
        router = router.route(path, handler.route_layer(may));
    }
    // Around everything, so that there is no path or method that it does not cover.
    router
        .layer(from_fn_with_state(shared.clone(), guard::<S>))
        .with_state(shared)
}

/// Lets in who is known, if the node is ready. Sees to it that every answer is JSON.
async fn guard<S: Site>(
    State(shared): State<Shared<S>>,
    mut request: Request,
    next: Next,
) -> Response {
    let header = request.headers().get(AUTHORIZATION);
    let token = header
        .and_then(|header| header.to_str().ok())
        .and_then(|header| header.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim());
    let Some(operator) = token.and_then(|token| shared.app.operators.find(token)) else {
        let message = "a valid bearer token is needed";
        let failure = Failure::new(StatusCode::UNAUTHORIZED, "unauthenticated", message);
        // Whoever it is has to come again.
        return ([(CONNECTION, "close")], failure).into_response();
    };
    let visitor = request.extensions().get::<Arc<Visitor>>();
    if visitor.is_none_or(|visitor| visitor.is_known().is_err()) {
        let message = "too many are connected";
        let failure = Failure::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", message);
        return ([(CONNECTION, "close")], failure).into_response();
    }
    request.extensions_mut().insert(operator.clone());
    if request.uri().path() != STATUS && !shared.app.board().status().ready {
        let message = "this node is not ready to serve operators";
        return Failure::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", message).into_response();
    }
    let Ok(response) = tokio::time::timeout(ANSWER, next.run(request)).await else {
        return Failure::timeout().into_response();
    };
    let status = response.status();
    let json = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind == JSON);
    if json || !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    // From the framework: no such route, a method that it does not have, a path that is no
    // text.
    let code = match status {
        StatusCode::NOT_FOUND => "not_found",
        _ if status.is_client_error() => "invalid",
        _ => "internal",
    };
    let message = status.canonical_reason().unwrap_or_default();
    Failure::new(status, code, message).into_response()
}

const JSON: &str = "application/json";

/// A request that was not carried out.
#[derive(Debug)]
struct Failure {
    status: StatusCode,
    error: api::Error,
}

impl Failure {
    fn new(status: StatusCode, code: &str, message: impl ToString) -> Self {
        let error = api::Error {
            code: code.to_owned(),
            message: message.to_string(),
            ..api::Error::default()
        };
        Self { status, error }
    }

    fn invalid(message: impl ToString) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid", message)
    }

    fn not_found(message: impl ToString) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    fn conflict(code: &str, message: impl ToString) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    fn timeout() -> Self {
        let message = "no answer in time: it may still be carried out";
        Self::new(StatusCode::GATEWAY_TIMEOUT, "timeout", message)
    }

    fn late() -> Self {
        let message = "the node was busy for too long: nothing was done";
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", message)
    }

    fn not_in_control<L: LogStore>(core: &SiteCore<L>) -> Self {
        let mut failure = Self::conflict("not_in_control", NotInControl);
        if let Some(site) = core.commander().lease().last_site() {
            site.as_str().clone_into(&mut failure.error.site_in_control);
        }
        failure
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = to_json(&self.error).unwrap_or_default();
        (self.status, [(CONTENT_TYPE, JSON)], body).into_response()
    }
}

/// An answer.
struct Json<M>(M);

impl<M: Message + Name> IntoResponse for Json<M> {
    fn into_response(self) -> Response {
        match to_json(&self.0) {
            Ok(json) => ([(CONTENT_TYPE, JSON)], json).into_response(),
            Err(error) => {
                Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", error).into_response()
            }
        }
    }
}

/// Who asks, and what for. An empty body is an empty message.
struct Asked<M>(Operator, M);

impl<M: Message + Name + Default, S: Sync> FromRequest<S> for Asked<M> {
    type Rejection = Failure;

    async fn from_request(request: Request<Body>, state: &S) -> Result<Self, Failure> {
        let (mut parts, body) = request.into_parts();
        let By(operator) = By::from_request_parts(&mut parts, state).await?;
        let body = to_bytes(body, LARGEST).await.map_err(|_| {
            let message = format!("the body cannot be read or has more than {LARGEST} bytes");
            Failure::new(StatusCode::PAYLOAD_TOO_LARGE, "invalid", message)
        })?;
        let message = if body.is_empty() {
            M::default()
        } else {
            from_json(&body).map_err(Failure::invalid)?
        };
        Ok(Self(operator, message))
    }
}

/// Who asks.
struct By(Operator);

impl<S: Sync> FromRequestParts<S> for By {
    type Rejection = Failure;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, Failure> {
        let operator = parts.extensions.get::<Operator>().cloned();
        let message = "nobody was let in";
        let unknown = || Failure::new(StatusCode::UNAUTHORIZED, "unauthenticated", message);
        Ok(Self(operator.ok_or_else(unknown)?))
    }
}

/// Acts on the road for an operator, and brings the copy up to date before the answer, so
/// that whoever gets the answer also sees what has changed.
async fn act<S: Site, T: Send + 'static>(
    shared: &Shared<S>,
    operator: &Operator,
    action: impl FnOnce(&mut SiteCore<S::Log>, Now) -> Result<(T, Vec<Dispatch>), Failure>
    + Send
    + 'static,
) -> Result<T, Failure> {
    let name = operator.name.clone();
    let since = tokio::time::Instant::now();
    let asked = shared.app.site.act(move |core, now| {
        if since.elapsed() >= LATE {
            return (Err(Failure::late()), Vec::new());
        }
        let done = core.on_behalf_of(&name, |core| {
            if core.in_control(now.uptime).is_none() {
                return Err(Failure::not_in_control(core));
            }
            action(core, now)
        });
        match done {
            Ok((answer, dispatches)) => {
                for Dispatch { command, .. } in &dispatches {
                    let CommandId {
                        device,
                        epoch,
                        sequence,
                    } = CommandId::of(command);
                    let plan = command
                        .plan
                        .as_ref()
                        .map_or("", |plan| plan.plan_id.as_str());
                    info!(operator = name, %device, epoch, plan, sequence, "command asked for");
                }
                (Ok(answer), dispatches)
            }
            Err(failure) => (Err(failure), Vec::new()),
        }
    });
    let stopped = |_| {
        let message = "the node has stopped: it may have been carried out";
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", message)
    };
    let answer = asked.await.map_err(stopped)?;
    // If this fails, the next one will show it.
    let _ = shared.app.refresh().await;
    answer
}

type Answer<M> = Result<Json<M>, Failure>;

async fn status<S: Site>(State(shared): State<Shared<S>>) -> Json<api::NodeStatus> {
    Json(shared.app.board().status().clone())
}

async fn view<S: Site>(State(shared): State<Shared<S>>) -> Response {
    let view = shared.app.board().view_json();
    ([(CONTENT_TYPE, JSON)], bytes::Bytes::from(view)).into_response()
}

async fn report_incident<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(operator, asked): Asked<api::ReportIncident>,
) -> Answer<api::Proposal> {
    let incident = incident_of(asked)?;
    work_out(&shared, &operator, incident, None).await
}

/// What an operator reports. The corridor and its lanes are looked up later.
fn incident_of(asked: api::ReportIncident) -> Result<Incident, Failure> {
    let kind = match asked.kind() {
        log::IncidentKind::Accident => IncidentKind::Collision,
        log::IncidentKind::Breakdown => IncidentKind::Breakdown,
        log::IncidentKind::Roadworks => IncidentKind::Roadworks,
        log::IncidentKind::Queue => IncidentKind::Congestion,
        log::IncidentKind::Hazard => IncidentKind::Hazard,
        log::IncidentKind::Unspecified => return Err(Failure::invalid("what kind of incident?")),
    };
    let id = if asked.incident_id.is_empty() {
        format!("{:016x}", random())
    } else if is_id(&asked.incident_id) {
        asked.incident_id
    } else {
        let message = "incident_id: up to 64 letters, digits, dashes, dots and underscores";
        return Err(Failure::invalid(message));
    };
    let lanes: Result<BTreeSet<u8>, _> = asked
        .blocked_lanes
        .iter()
        .map(|l| (*l).try_into())
        .collect();
    Ok(Incident {
        id: IncidentId::new(id),
        kind,
        corridor: asked.corridor.as_str().into(),
        position_m: asked.position_m,
        blocked_lanes: lanes.map_err(|_| Failure::invalid("no such lane"))?,
    })
}

/// The longest stretch before an incident that an operator can ask to be slowed down.
const LONGEST_HOLD_M: u32 = 50_000;

async fn adjust<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(operator, asked): Asked<api::AdjustIncident>,
) -> Answer<api::Proposal> {
    let incident = asked
        .incident
        .ok_or_else(|| Failure::invalid("what has happened?"))?;
    let incident = incident_of(incident)?;
    if asked
        .incident_kmh
        .is_some_and(|kmh| !(10..=130).contains(&kmh))
    {
        return Err(Failure::invalid("incident_kmh: from 10 to 130"));
    }
    if asked.hold_m > LONGEST_HOLD_M {
        let message = format!("hold_m: up to {LONGEST_HOLD_M}");
        return Err(Failure::invalid(message));
    }
    let signs = asked.signs.into_iter();
    let signs = signs.map(|sign| {
        // A value of a kind that this release does not know must not leave the sign out.
        let unclear = sign
            .value
            .as_ref()
            .is_some_and(|value| value.value.is_none());
        let value = (!unclear).then_some(sign.value);
        let unclear = || Failure::invalid(format!("what should {} show?", sign.device_id));
        Ok((DeviceId::new(&sign.device_id), value.ok_or_else(unclear)?))
    });
    let replaces = Some(asked.replaces).filter(|plan| !plan.is_empty());
    let changes = Changes {
        incident_kmh: asked.incident_kmh,
        hold_m: asked.hold_m,
        signs: signs.collect::<Result<_, Failure>>()?,
        replaces: replaces.map(PlanId::new),
    };
    work_out(&shared, &operator, incident, Some(changes)).await
}

async fn work_out<S: Site>(
    shared: &Shared<S>,
    operator: &Operator,
    incident: Incident,
    changes: Option<Changes>,
) -> Answer<api::Proposal> {
    let start = shared.app.start;
    let proposal = act(shared, operator, move |core, now| {
        let corridor = core.road().corridors.get(&incident.corridor);
        let corridor = corridor.ok_or_else(|| Failure::invalid("no such corridor"))?;
        let known = 1..=corridor.lanes_at(incident.position_m);
        if !incident
            .blocked_lanes
            .iter()
            .all(|lane| known.contains(lane))
        {
            return Err(Failure::invalid("no such lane"));
        }
        let changes = changes.unwrap_or_default();
        for (sign, value) in &changes.signs {
            if !core.road().signs().any(|known| known == sign) {
                return Err(Failure::invalid(format!("no such sign: {sign}")));
            }
            let can_show = |value| core.road().can_show(sign, value);
            if !value.as_ref().is_none_or(can_show) {
                return Err(Failure::invalid(format!("{sign} cannot show that")));
            }
        }
        let start = start_of(start, core);
        match core.propose_changed(now, incident, changes) {
            Ok((id, proposal)) => Ok((show(start, id, proposal), Vec::new())),
            Err(error @ ProposeError::NoSuchPlan) => Err(Failure::not_found(error)),
            Err(error @ ProposeError::Closed) => Err(Failure::conflict("closed", error)),
            Err(error @ ProposeError::NotReady) => Err(Failure::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "not_ready",
                error,
            )),
        }
    });
    proposal.await.map(Json)
}

fn is_id(id: &str) -> bool {
    let fits = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    id.len() <= 64 && id.chars().all(fits)
}

/// Tells the proposals of one start of a node from those of another, also if the site behind this API
/// goes on to another node (spec 034, A11).
fn start_of<L: LogStore>(start: u64, core: &SiteCore<L>) -> u64 {
    let replica = core.replica();
    let since = replica.started_at().as_millis().to_le_bytes();
    let node = fnv(FNV_OFFSET, replica.node().as_str().as_bytes());
    start ^ fnv(node, &since)
}

fn proposal_id(start: u64, id: ProposalId) -> String {
    format!("{start:016x}-{}", id.0)
}

fn show(start: u64, id: ProposalId, proposal: &Proposal) -> api::Proposal {
    let incident = api::Incident {
        corridor: proposal.incident.corridor.as_str().to_owned(),
        incident: Some(incident_event(&proposal.incident)),
    };
    let signs = proposal
        .devices
        .iter()
        .map(|(device, proposed)| api::ProposedSign {
            device_id: device.as_str().to_owned(),
            value: Some(proposed.value.clone()),
            distance_m: proposed.distance_m,
        });
    let skipped = proposal.skipped.iter().map(|d| d.as_str().to_owned());
    api::Proposal {
        proposal_id: proposal_id(start, id),
        incident: Some(incident),
        road_version: proposal.road_version,
        signs: signs.collect(),
        skipped: skipped.collect(),
        conflicts: proposal.conflicts.iter().map(show_conflict).collect(),
    }
}

fn show_conflict(conflict: &Conflict) -> api::Conflict {
    let (kind, ConflictingSigns { sign, other, plan }) = match conflict {
        Conflict::OpposingArrows(signs) => ("opposing_arrows", signs),
        Conflict::ArrowIntoClosedLane(signs) => ("arrow_into_closed_lane", signs),
    };
    let plan = plan.as_ref().map(|plan| plan.as_str().to_owned());
    api::Conflict {
        kind: kind.to_owned(),
        sign: sign.as_str().to_owned(),
        other: other.as_str().to_owned(),
        plan_id: plan.unwrap_or_default(),
    }
}

/// The proposal with this ID, exactly as it was given out. One of an earlier start of this node is
/// another.
fn proposal_of(start: u64, text: &str) -> Result<ProposalId, Failure> {
    let number = text.rsplit_once('-').and_then(|(_, n)| n.parse().ok());
    let id = number.map(ProposalId);
    id.filter(|id| proposal_id(start, *id) == text)
        .ok_or_else(|| Failure::not_found(ConfirmError::Unknown))
}

/// Asks the core of a node, whether it is in control or not. Changes nothing.
async fn look<S: Site, T: Send + 'static>(
    shared: &Shared<S>,
    look: impl FnOnce(&SiteCore<S::Log>, Now) -> T + Send + 'static,
) -> Result<T, Failure> {
    let asked = shared
        .app
        .site
        .act(move |core, now| (look(core, now), Vec::new()));
    asked.await.map_err(|_| Failure::timeout())
}

async fn working<S: Site>(
    State(shared): State<Shared<S>>,
    Path(proposal): Path<String>,
) -> Answer<api::Working> {
    let start = shared.app.start;
    let working = look(&shared, move |core, _| {
        let id = proposal_of(start_of(start, core), &proposal)?;
        let unknown = || Failure::not_found(ConfirmError::Unknown);
        core.proposal(id).map(show::working).ok_or_else(unknown)
    });
    working.await?.map(Json)
}

async fn cabinets<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Cabinets> {
    let cabinets = look(&shared, show::cabinets).await?;
    Ok(Json(cabinets))
}

async fn alarms<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::StandingAlarms> {
    let alarms = look(&shared, show::alarms).await?;
    Ok(Json(alarms))
}

/// Any node takes this, because it changes nothing on the road (spec 044, A3).
async fn acknowledge<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(operator, asked): Asked<api::AcknowledgeAlarms>,
) -> Answer<api::Acknowledged> {
    let name = operator.name;
    let seen = shared.app.site.act(move |core, now| {
        let seen = core.acknowledge_alarms(now, &name, &asked.keys);
        (seen, Vec::new())
    });
    let seen = seen.await.map_err(|_| Failure::timeout())?;
    let keys: Vec<_> = seen.into_iter().map(|alarm| alarm.key).collect();
    Ok(Json(api::Acknowledged { keys }))
}

async fn detectors<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Detectors> {
    let detectors = look(&shared, show::detectors).await?;
    Ok(Json(detectors))
}

async fn machines<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Machines> {
    let machines = look(&shared, show::machines).await?;
    Ok(Json(machines))
}

async fn sharing<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Sharing> {
    let sharing = look(&shared, show::sharing).await?;
    Ok(Json(sharing))
}

async fn signs<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Signs> {
    let signs = look(&shared, show::signs).await?;
    Ok(Json(signs))
}

/// Moves signs to another field processor (ADR 0024). Those that cannot go there stay, and the others move.
async fn place_signs<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(operator, asked): Asked<api::PlaceSigns>,
) -> Answer<api::SignsPlaced> {
    let devices = asked.device_ids;
    if devices.is_empty() || !devices.iter().all(|id| is_id(id)) {
        return Err(Failure::invalid("device_ids: which signs?"));
    }
    let field = Some(asked.field_processor_id).filter(|field| !field.is_empty());
    let field = field.map(|field| token(&field).map(FieldProcessorId::new));
    let field = field.transpose().map_err(Failure::invalid)?;
    let devices: BTreeSet<_> = devices.into_iter().map(DeviceId::new).collect();
    info!(
        operator = operator.name,
        ?devices,
        ?field,
        "a move of signs asked for"
    );
    let placed = act(&shared, &operator, move |core, now| {
        let placed = core.place_devices(now, &devices, field.as_ref());
        let placed = placed.map_err(|_| Failure::not_in_control(core))?;
        let placed = api::SignsPlaced {
            device_ids: placed
                .moved
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect(),
            refused: placed
                .refused
                .iter()
                .map(|(id, why)| api::NotPlaced {
                    device_id: id.as_str().to_owned(),
                    reason: why.to_string(),
                })
                .collect(),
        };
        Ok((placed, Vec::new()))
    });
    Ok(Json(placed.await?))
}

async fn order_field<S: Site>(
    State(shared): State<Shared<S>>,
    Path(field): Path<String>,
    Asked(operator, asked): Asked<api::GiveFieldOrder>,
) -> Answer<api::FieldOrderGiven> {
    use api::give_field_order::What as Wanted;
    let what = match asked.what {
        Some(Wanted::RestartService(name)) if token(&name).is_ok() => What::RestartService(name),
        Some(Wanted::RestartMachine(true)) => What::RestartMachine(true),
        Some(Wanted::SwitchFeature(switch)) if token(&switch.name).is_ok() => {
            What::SwitchFeature(switch)
        }
        _ => return Err(Failure::invalid("which service, or the machine?")),
    };
    let field = token(&field).map_err(Failure::invalid)?;
    let field = FieldProcessorId::new(field);
    info!(operator = operator.name, %field, ?what, "order for a field processor asked for");
    let order_id = act(&shared, &operator, move |core, now| {
        let given = core.order_field(now, &field, what);
        given
            .map(|id| (id, Vec::new()))
            .map_err(|error| match error {
                OrderError::NotInControl(_) => Failure::not_in_control(core),
                OrderError::Silent => Failure::conflict("silent", error),
            })
    });
    let order_id = order_id.await?;
    Ok(Json(api::FieldOrderGiven { order_id }))
}

async fn nodes<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Nodes> {
    let nodes = look(&shared, show::nodes).await?;
    Ok(Json(nodes))
}

async fn adjustments<S: Site>(
    State(shared): State<Shared<S>>,
    Path(plan): Path<String>,
) -> Answer<api::AdjustIncident> {
    let plan = PlanId::new(plan);
    let known = look(&shared, move |core, _| {
        core.changes_of(&plan).map(show::adjustments)
    });
    let unknown = || Failure::not_found("this node has not confirmed that plan");
    known.await?.map(Json).ok_or_else(unknown)
}

async fn change_group<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(operator, asked): Asked<api::ChangeGroup>,
) -> Answer<api::RoadChanged> {
    let api::ChangeGroup {
        device_ids,
        by_distance,
    } = asked;
    if device_ids.is_empty() || !device_ids.iter().all(|id| is_id(id)) {
        return Err(Failure::invalid("device_ids: which speed signs?"));
    }
    let name = operator.name;
    info!(operator = name, signs = ?device_ids, by_distance, "group of speed signs asked for");
    let signs = device_ids.into_iter().map(DeviceId::new).collect();
    let changed = shared.app.site.change_group(signs, by_distance).await;
    let stopped = |_| {
        let message = "the node has stopped: it may have been carried out";
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", message)
    };
    match changed.map_err(stopped)? {
        GroupChange::Done(version) => Ok(Json(api::RoadChanged { version })),
        GroupChange::Refused(problem) => Err(Failure::invalid(problem)),
        GroupChange::NotHere => Err(Failure::conflict(
            "not_here",
            "a node only reads versions of the road: use `caudalis config group`",
        )),
    }
}

async fn layout<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Layout> {
    let layout = look(&shared, |core, _| show::layout(core.road())).await?;
    Ok(Json(api::Layout {
        can_change_groups: shared.app.site.can_change_groups(),
        ..layout
    }))
}

async fn road<S: Site>(State(shared): State<Shared<S>>) -> Answer<api::Road> {
    let road = look(&shared, |core, _| show::road(core.road())).await?;
    Ok(Json(road))
}

async fn confirm<S: Site>(
    State(shared): State<Shared<S>>,
    Path(proposal): Path<String>,
    Asked(operator, asked): Asked<api::Confirm>,
) -> Answer<api::Confirmed> {
    put_in_force(&shared, &operator, &proposal, asked.accept_conflicts, None).await
}

async fn confirm_anyway<S: Site>(
    State(shared): State<Shared<S>>,
    Path(proposal): Path<String>,
    Asked(operator, asked): Asked<api::OverrideWarnings>,
) -> Answer<api::Confirmed> {
    let reason = asked.reason.trim();
    if reason.is_empty() || reason.chars().count() > LONGEST_REASON {
        let message = format!("reason: say why, in up to {LONGEST_REASON} characters");
        return Err(Failure::invalid(message));
    }
    let (accept, reason) = (asked.accept_conflicts, Some(reason.to_owned()));
    put_in_force(&shared, &operator, &proposal, accept, reason).await
}

async fn put_in_force<S: Site>(
    shared: &Shared<S>,
    operator: &Operator,
    proposal: &str,
    accept_conflicts: bool,
    override_reason: Option<String>,
) -> Answer<api::Confirmed> {
    let (start, proposal) = (shared.app.start, proposal.to_owned());
    let plan = act(shared, operator, move |core, now| {
        let id = proposal_of(start_of(start, core), &proposal)?;
        let confirmed = match override_reason {
            Some(reason) => core.confirm_anyway(now, id, accept_conflicts, &reason),
            None => core.confirm(now, id, accept_conflicts),
        };
        confirmed.map_err(|error| match &error {
            ConfirmError::NotInControl(_) => Failure::not_in_control(core),
            ConfirmError::Unknown => Failure::not_found(error),
            ConfirmError::Empty => Failure::conflict("empty", error),
            ConfirmError::Outdated => Failure::conflict("outdated", error),
            ConfirmError::Closed => Failure::conflict("closed", error),
            ConfirmError::Conflicts(conflicts) => {
                let mut failure = Failure::conflict("conflicts", &error);
                failure.error.conflicts = conflicts.iter().map(show_conflict).collect();
                failure
            }
            ConfirmError::Warnings(warnings) => {
                let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
                let message = format!("{error}: {}", warnings.join("; "));
                Failure::conflict("warnings", message)
            }
        })
    });
    let plan_id = plan.await?.as_str().to_owned();
    Ok(Json(api::Confirmed { plan_id }))
}

fn not_cleared<L: LogStore>(core: &SiteCore<L>, error: ClearError) -> Failure {
    match error {
        ClearError::NotInControl(_) => Failure::not_in_control(core),
        ClearError::Unknown => Failure::not_found(error),
    }
}

async fn clear_plan<S: Site>(
    State(shared): State<Shared<S>>,
    Path(plan): Path<String>,
    By(operator): By,
) -> Answer<api::Done> {
    let plan = PlanId::new(plan);
    act(&shared, &operator, move |core, now| {
        let cleared = core.clear(now, &plan);
        cleared
            .map(|sent| ((), sent))
            .map_err(|error| not_cleared(core, error))
    })
    .await?;
    Ok(Json(api::Done {}))
}

async fn close_incident<S: Site>(
    State(shared): State<Shared<S>>,
    Path(incident): Path<String>,
    By(operator): By,
) -> Answer<api::Done> {
    let incident = IncidentId::new(incident);
    act(&shared, &operator, move |core, now| {
        let closed = core.close_incident(now, &incident);
        closed
            .map(|()| ((), Vec::new()))
            .map_err(|error| not_cleared(core, error))
    })
    .await?;
    Ok(Json(api::Done {}))
}

async fn set_override<S: Site>(
    State(shared): State<Shared<S>>,
    Path(device): Path<String>,
    Asked(operator, asked): Asked<api::SetOverride>,
) -> Answer<api::CommandSent> {
    let value = asked.value.filter(|value| value.value.is_some());
    let value = value.ok_or_else(|| Failure::invalid("what should the sign show?"))?;
    command(&shared, &operator, device, Some(value)).await
}

async fn release_override<S: Site>(
    State(shared): State<Shared<S>>,
    Path(device): Path<String>,
    By(operator): By,
) -> Answer<api::CommandSent> {
    command(&shared, &operator, device, None).await
}

async fn command<S: Site>(
    shared: &Shared<S>,
    operator: &Operator,
    device: String,
    value: Option<OutputValue>,
) -> Answer<api::CommandSent> {
    let device = DeviceId::new(device);
    let sent = act(shared, operator, move |core, now| {
        if !core.knows(&device) {
            return Err(Failure::not_found("no such device"));
        }
        if let Some(value) = &value
            && !core.road().can_show(&device, value)
        {
            return Err(Failure::invalid("this sign cannot show that"));
        }
        let sent = core.command(now, &device, value);
        let sent = sent.map_err(|error| match error {
            CommandError::NotInControl(_) => Failure::not_in_control(core),
            CommandError::OffTheRoad => Failure::conflict("off_the_road", error),
        })?;
        let command = &sent.command;
        let answer = api::CommandSent {
            device_id: command.device_id.clone(),
            epoch: command.epoch(),
            sequence: command.sequence(),
            expires_at_ms: command.expires_at_ms(),
        };
        Ok((answer, vec![sent]))
    });
    sent.await.map(Json)
}

async fn command_state<S: Site>(
    State(shared): State<Shared<S>>,
    Path((device, epoch, sequence)): Path<(String, u64, u64)>,
) -> Answer<api::CommandState> {
    let id = CommandId {
        device: DeviceId::new(device),
        epoch,
        sequence,
    };
    let asked = shared.app.site.act(move |core, _| {
        let desk = core.commander().desk();
        let status = desk.and_then(|desk| desk.sent().get(&id)).cloned();
        (status, Vec::new())
    });
    let status = asked.await.map_err(|_| Failure::timeout())?;
    let status = status.ok_or_else(|| {
        Failure::not_found("this node has not sent that command since it took control")
    })?;
    let mut state = api::CommandState::default();
    let progress = match status {
        CommandStatus::Pending { .. } => api::CommandProgress::Pending,
        CommandStatus::Applied => api::CommandProgress::Applied,
        CommandStatus::Unconfirmed => api::CommandProgress::Unconfirmed,
        CommandStatus::Refused(result) => {
            state.set_result(result);
            api::CommandProgress::Refused
        }
    };
    state.set_progress(progress);
    Ok(Json(state))
}

/// How long to wait for the canary to answer through the second site too.
const BOTH: Duration = Duration::from_millis(500);
/// How long to wait for any answer. Whoever asked gives up after 900 ms (spec 013, A4), and has to
/// hear of this before.
const PROBED: Duration = Duration::from_millis(800);
/// How often to look.
const LOOK: Duration = Duration::from_millis(20);

/// Sends a probe and waits for what becomes of it (spec 013).
async fn probe<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(..): Asked<api::Done>,
) -> Answer<api::Probed> {
    let since = tokio::time::Instant::now();
    let sent = shared.app.site.act(move |core, now| {
        // Whoever asked has given up by now, and has asked again.
        if since.elapsed() >= BOTH {
            return (Err(Failure::late()), Vec::new());
        }
        match core.probe(now) {
            Ok(sent) => (Ok(CommandId::of(&sent.command)), vec![sent]),
            Err(error) => {
                let failure = match error {
                    ProbeError::NotInControl(_) => Failure::not_in_control(core),
                    ProbeError::NoCanary => Failure::conflict("no_canary", error),
                };
                (Err(failure), Vec::new())
            }
        }
    });
    let id = sent.await.map_err(|_| Failure::timeout())??;
    loop {
        tokio::time::sleep(LOOK).await;
        let asked = id.clone();
        let known = shared.app.site.act(move |core, _| {
            let known = core.probed(&asked);
            let known = known.map(|(probe, all)| (probe.clone(), all));
            // The tenure has ended in the meantime, so nobody hears of the answer.
            (known.ok_or_else(|| Failure::not_in_control(core)), vec![])
        });
        let (probe, all) = known.await.map_err(|_| Failure::timeout())??;
        let patience = if probe.applied { BOTH } else { PROBED };
        if all || since.elapsed() >= patience {
            return Ok(Json(api::Probed {
                epoch: id.epoch,
                sequence: id.sequence,
                applied: probe.applied,
                sites: probe.ways.iter().map(SiteId::to_string).collect(),
            }));
        }
    }
}

async fn hand_over<S: Site>(
    State(shared): State<Shared<S>>,
    Asked(operator, asked): Asked<api::HandOver>,
) -> Answer<api::Done> {
    // It goes to the audit log, whatever it is.
    let to = token(&asked.to_site).map(SiteId::new);
    let to = to.map_err(Failure::invalid)?;
    let reason = asked.override_reason.trim().to_owned();
    if reason.len() > LONGEST_REASON || reason.contains(char::is_control) {
        let message = "override_reason: one line of up to 500 bytes";
        return Err(Failure::invalid(message));
    }
    info!(operator = operator.name, %to, reason, "handover asked for");
    // If whoever asked hangs up, it is carried out all the same, and has to be recorded.
    let done = tokio::spawn(async move {
        let (name, site, why) = (operator.name.clone(), to.clone(), reason.clone());
        let done = act(&shared, &operator, move |core, now| {
            let reason = Some(why.as_str()).filter(|why| !why.is_empty());
            let done = core.hand_over(now.uptime, &to, reason);
            done.map(|overridden| (overridden, Vec::new()))
                .map_err(|error| match error {
                    HandoverError::NotInControl(_) => Failure::not_in_control(core),
                    HandoverError::NotReady => Failure::conflict("no_successor", error),
                    HandoverError::Shut(_) => Failure::conflict("gate_shut", error),
                    HandoverError::Differs(_) => Failure::conflict("gate_mismatch", error),
                })
        })
        .await;
        // Whoever tried to override it is known too.
        let tried = || Overridden {
            reason: reason.clone(),
            ..Overridden::default()
        };
        shared.app.site.tell(NodeEvent::HandoverAsked {
            operator: name,
            to: site,
            refused: done.as_ref().err().map(|f| f.error.message.clone()),
            overridden: match &done {
                Ok(overridden) => overridden.clone(),
                Err(_) => (!reason.is_empty()).then(tried),
            },
        });
        done
    });
    done.await.map_err(|_| Failure::timeout())??;
    Ok(Json(api::Done {}))
}

async fn watch<S: Site>(
    State(shared): State<Shared<S>>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, Failure> {
    let place = shared.watchers.clone().try_acquire_owned().map_err(|_| {
        let message = "too many are watching";
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", message)
    })?;
    let upgrade = upgrade.max_message_size(LARGEST).max_frame_size(LARGEST);
    Ok(upgrade.on_upgrade(move |socket| follow(shared, socket, place)))
}

/// Sends a snapshot, then every change. What the watcher says does not matter.
async fn follow<S: Site>(shared: Shared<S>, mut socket: WebSocket, _place: OwnedSemaphorePermit) {
    let (mut first, mut updates) = shared.app.board().watch();
    let mut ping = tokio::time::interval(PING);
    let mut heard = tokio::time::Instant::now();
    if send(&mut socket, Frame::Text(first)).await.is_err() {
        return;
    }
    loop {
        let frame = tokio::select! {
            update = updates.recv() => match update {
                Ok(update) => Frame::Text(update),
                Err(RecvError::Lagged(_)) => {
                    (first, updates) = shared.app.board().watch();
                    Frame::Text(first)
                }
                Err(RecvError::Closed) => {
                    let close = CloseFrame {
                        code: close_code::AGAIN,
                        reason: "not ready".into(),
                    };
                    let _ = send(&mut socket, Frame::Close(Some(close))).await;
                    return;
                }
            },
            said = socket.recv() => match said {
                Some(Ok(_)) => {
                    heard = tokio::time::Instant::now();
                    continue;
                }
                _ => return,
            },
            _ = ping.tick() => {
                if heard.elapsed() >= GONE {
                    return warn!("a watcher does not answer");
                }
                Frame::Ping(bytes::Bytes::new())
            }
        };
        if send(&mut socket, frame).await.is_err() {
            return;
        }
    }
}

async fn send(socket: &mut WebSocket, frame: Frame) -> Result<(), ()> {
    let sent = tokio::time::timeout(GONE, socket.send(frame)).await;
    sent.map_err(drop)?.map_err(drop)
}
