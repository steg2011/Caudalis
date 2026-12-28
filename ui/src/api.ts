// The operator API (spec 008) as protobuf JSON: what this interface uses of it. The messages are
// in crates/proto/proto/caudalis/api/v1/api.proto.

import { roadOf } from "./road";

export type LaneState =
  | "LANE_STATE_UNSPECIFIED"
  | "LANE_STATE_OPEN"
  | "LANE_STATE_MERGE_LEFT"
  | "LANE_STATE_MERGE_RIGHT"
  | "LANE_STATE_CLOSED";

/** One of these is there. */
export interface OutputValue {
  speedKmh?: number;
  lane?: LaneState;
  text?: string;
  blank?: object;
}

export type IncidentKind =
  | "INCIDENT_KIND_ACCIDENT"
  | "INCIDENT_KIND_BREAKDOWN"
  | "INCIDENT_KIND_ROADWORKS"
  | "INCIDENT_KIND_QUEUE"
  | "INCIDENT_KIND_HAZARD";

export interface NodeStatus {
  nodeId: string;
  siteId: string;
  release: string;
  ready: boolean;
  inControl: boolean;
  siteInControl: string;
  road?: { version: string; wanted: string; problem: string; file: boolean };
}

export interface PlanValue {
  claim?: { planId: string; priority: number; distanceM: number };
  value?: OutputValue;
}

/** What each source wants of a sign, the strongest first. */
export interface Slots {
  localMaintenance?: OutputValue | null;
  operator?: OutputValue | null;
  plans: PlanValue[];
  algorithm?: OutputValue | null;
  localFallback?: OutputValue | null;
  unknown: boolean;
}

export interface DeviceReport {
  deviceId: string;
  output?: OutputValue | null;
  slots?: Slots | null;
  faulty: boolean;
  refusal?: { value?: OutputValue; reason: string } | null;
}

export interface Device {
  report?: DeviceReport;
  silent: boolean;
}

export interface Incident {
  corridor: string;
  incident?: {
    incidentId: string;
    kind: IncidentKind;
    positionM: number;
    blockedLanes: number[];
  };
}

export interface PlanSigns {
  planId: string;
  incidentId: string;
  signs: { deviceId: string; claim?: PlanValue }[];
}

export interface Plan {
  plan?: PlanSigns;
  progress: string;
  missing: string[];
}

export interface Alarm {
  number: string;
  atMs: string;
  kind: string;
  planId: string;
  devices: string[];
  detail: string;
}

export interface View {
  status?: NodeStatus;
  devices: Device[];
  incidents: Incident[];
  plans: Plan[];
  alarms: Alarm[];
}

export interface SpeedSign {
  deviceId: string;
  /** Where it stands itself. */
  positionM: number;
}

/** The signs at one place. */
export interface Gantry {
  positionM: number;
  /** The speed signs that act together here, from left to right. */
  speeds: SpeedSign[];
  /** An administrator has put them together, or apart. */
  byHand: boolean;
  message: string;
  lanes: { lane: number; deviceId: string }[];
}

/** From here on there are so many lanes. */
export interface LaneChange {
  positionM: number;
  lanes: number;
  /** Those that begin or end are on the left. */
  onLeft: boolean;
}

export interface Corridor {
  id: string;
  normalKmh: number;
  limits: { positionM: number; kmh: number }[];
  maxStepKmh: number;
  /** At the start. */
  lanes: number;
  laneChanges: LaneChange[];
  maxDistanceM?: number;
  gantries: Gantry[];
  joins?: { lengthM: number; corridor: string; positionM: number };
}

export interface Road {
  version: string;
  canChangeGroups: boolean;
  corridors: Corridor[];
}

/** What the platform says about the road. `roadOf` puts it together with the layout. */
export interface RoadAnswer {
  version: string;
  corridors: (Omit<Corridor, "laneChanges" | "gantries"> & {
    gantries: (Omit<Gantry, "speeds" | "byHand"> & { speed: string })[];
  })[];
}

export interface Layout {
  version: string;
  corridors: {
    id: string;
    laneChanges: LaneChange[];
    groups: { positionM: number; signs: SpeedSign[]; byHand: boolean }[];
  }[];
  canChangeGroups: boolean;
}

export interface Conflict {
  kind: string;
  sign: string;
  other: string;
  planId: string;
}

export interface Proposal {
  proposalId: string;
  signs: { deviceId: string; value?: OutputValue; distanceM: number }[];
  skipped: string[];
  conflicts: Conflict[];
}

export interface Warning {
  kind: string;
  detail: string;
}

export interface WorkedSign {
  deviceId: string;
  corridor: string;
  positionM: number;
  distanceM: number;
  reason: string;
  kmh: number;
  lane: number;
}

export interface Working {
  warnings: Warning[];
  signs: WorkedSign[];
}

export interface ReportIncident {
  incidentId: string;
  corridor: string;
  kind: IncidentKind;
  positionM: number;
  blockedLanes: number[];
}

/** How an operator wants the plan of an incident (spec 034). */
export interface Adjusted {
  incident: ReportIncident;
  /** The limit at the incident, if it is not the one that belongs to its kind. */
  incidentKmh?: number;
  /** The limit begins at least so many metres before the incident. */
  holdM: number;
  /** Set by hand. Without a value the sign is left out. */
  signs: { deviceId: string; value?: OutputValue }[];
  /** The plan in force that this is to replace. */
  replaces: string;
}

export interface Cabinet {
  fieldProcessorId: string;
  devices: string[];
  heardMsAgo: string;
  silent: boolean;
  startedAtMs: string;
  unsaved: boolean;
  revision: string;
}

/** Somewhere on the road. */
export interface Place {
  corridor: string;
  positionM: number;
  lanes: number[];
}

/** Something that is wrong, or was and that nobody has acknowledged (spec 044). */
export interface StandingAlarm {
  key: string;
  kind: string;
  priority: string;
  detail: string;
  deviceIds: string[];
  planId: string;
  place?: Place;
  sinceMs: string;
  /** "0" as long as it stands. */
  endedMs: string;
  times: number;
  acknowledged?: { operator: string; atMs: string };
}

/** What an incident detection camera sees (spec 045). */
export interface Camera {
  cameraId: string;
  corridor: string;
  positionM: number;
  healthy: boolean;
  /** `lanes` is empty if it is beside them. */
  detections: { incident: string; lanes: number[] }[];
}

export interface RoadCamera {
  camera: Camera;
  source: string;
  /** What it sees is known now. If not, this is what was last known. */
  known: boolean;
}

export interface RoadLoops {
  stationId: string;
  corridor: string;
  positionM: number;
  lanes: number;
  fieldProcessorId: string;
  /** Absent if it has never measured. */
  last?: { vehicles: number; speedKmh: number; occupancyPermille: number };
  heardMsAgo: string;
  silent: boolean;
  congested: boolean;
}

export interface Detectors {
  sources: { name: string; problem: string }[];
  cameras: RoadCamera[];
  loops: RoadLoops[];
}

/** The simulated cameras and loops of the demonstration, and what somebody has done to them. */
export interface Traffic {
  cameras: (Installed & { off: boolean; sees: { what: string; lanes: number[] }[] })[];
  loops: (Installed & { faults: string[] })[];
  cameraServerOff: boolean;
  cameraServer: string;
}

interface Installed {
  name: string;
  corridor: string;
  positionM: number;
}

/** Which signs several field processors could drive, and how full those are (spec 042). */
export interface Sharing {
  fields: { fieldProcessorId: string; devices: number; most: number; shared: number; roomElsewhere: number }[];
  devices: { deviceId: string; home: string; holder: string }[];
}

/** What a sign is and which field processor drives it (spec 046). */
export interface SignInfo {
  deviceId: string;
  /** Absent until its field processor has told of it. */
  link?: {
    protocol: string;
    address: string;
    rows: number;
    columns: number;
    /** The size is in characters, and not in pixels. */
    characters: boolean;
    serial: boolean;
    answers: boolean;
    driver: string;
    /** Signs with the same text are on one controller, and move together. */
    controller: string;
  } | null;
  /** Empty if none drives it. */
  fieldProcessorId: string;
  /** An administrator has chosen it, or it is the one of the installation. */
  preferred: string;
  installed: string;
  /** Several field processors can reach it. */
  shared: boolean;
  moving: boolean;
  heardMsAgo?: string;
}

export interface SignsPlaced {
  deviceIds: string[];
  refused: { deviceId: string; reason: string }[];
}

/** What the manager of a field processor says of its machine (spec 041). What it could not read is absent. */
export interface MachineReport {
  fieldProcessorId: string;
  model: string;
  system: string;
  kernel: string;
  architecture: string;
  processors: number;
  loadPermille?: number;
  memoryBytes?: string;
  memoryAvailableBytes?: string;
  storageBytes?: string;
  storageFreeBytes?: string;
  temperatureC?: number;
  upMs?: string;
  addresses: { interface: string; address: string }[];
  services: MachineService[];
  release: string;
  simulated: boolean;
}

export interface MachineService {
  name: string;
  title: string;
  feature: boolean;
  enabled: boolean;
  state: string;
  sinceMs?: string;
  restarts: number;
  memoryBytes?: string;
  loadPermille?: number;
  deviceIds: string[];
}

export interface FieldOrderState {
  orderId: string;
  what: string;
  operator: string;
  givenMsAgo: string;
  state: "waiting" | "done" | "refused" | "unanswered";
  problem: string;
}

export interface Machine {
  report: MachineReport;
  heardMsAgo: string;
  silent: boolean;
  orders: FieldOrderState[];
}

/** One of the three. */
export interface FieldOrder {
  restartService?: string;
  restartMachine?: true;
  switchFeature?: { name: string; on: boolean };
}

export interface SiteNode {
  nodeId: string;
  siteId: string;
  answers: boolean;
  heardMsAgo?: string;
  ready: boolean;
  complete: boolean;
  release: string;
  roadVersion: string;
  roadProblem: string;
}

/** What the demonstration can break. */
export interface Simulation {
  parts: Part[];
  connectedTo: string;
}

export interface Part {
  name: string;
  kind: "server" | "cabinet" | "link" | "sign";
  place: string;
  faults: { name: string; active: boolean }[];
}

/** What somebody in front of a simulated sign sees, and the line to its controller. */
export interface SignFace {
  controller: string;
  address: number;
  number: number;
  kind: "VMS" | "LUMS" | "VSS";
  online: boolean;
  rows: number;
  columns: number;
  /** A colour code for each pixel, in base64. */
  pixels: string;
  lines: string[];
  ring: boolean;
  packets: { sent: boolean; text: string }[];
  protocol: "RTA" | "NTCIP";
}

/** The platform refused, or could not be reached. */
export class Refused extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

export class Api {
  constructor(private readonly token: string) {}

  async ask<T>(method: string, path: string, body?: unknown): Promise<T> {
    let answer: Response;
    try {
      answer = await fetch(path, {
        method,
        headers: { authorization: `Bearer ${this.token}` },
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: AbortSignal.timeout(10_000),
      });
    } catch {
      throw new Refused(0, "unreachable", "The platform does not answer.");
    }
    const text = await answer.text();
    if (answer.ok) return JSON.parse(text) as T;
    let error = { code: "", message: text || `status ${answer.status}` };
    try {
      error = { ...error, ...(JSON.parse(text) as typeof error) };
    } catch {
      // Not from the API. The text will have to do.
    }
    throw new Refused(answer.status, error.code, error.message);
  }

  view = () => this.ask<View>("GET", "/v1/view");
  road = async (): Promise<Road> => {
    const [road, layout] = await Promise.all([
      this.ask<RoadAnswer>("GET", "/v1/road"),
      this.ask<Layout>("GET", "/v1/layout"),
    ]);
    return roadOf(road, layout);
  };
  /** These speed signs act together from now on, or the one of them alone. */
  setGroup = (deviceIds: string[], byDistance = false) =>
    this.ask<{ version: string }>("PUT", "/v1/groups", { deviceIds, byDistance });
  cabinets = () => this.ask<{ cabinets: Cabinet[] }>("GET", "/v1/cabinets");
  alarms = () => this.ask<{ alarms: StandingAlarm[]; nowMs: string }>("GET", "/v1/alarms");
  acknowledge = (keys: string[]) => this.ask<{ keys: string[] }>("POST", "/v1/alarms/acknowledge", { keys });
  detectors = () => this.ask<Detectors>("GET", "/v1/detectors");
  machines = () => this.ask<{ machines: Machine[] }>("GET", "/v1/machines");
  sharing = () => this.ask<Sharing>("GET", "/v1/sharing");
  signs = () => this.ask<{ signs: SignInfo[] }>("GET", "/v1/signs");
  /** To this field processor, or back to the one of the installation. */
  placeSigns = (deviceIds: string[], fieldProcessorId: string) =>
    this.ask<SignsPlaced>("PUT", "/v1/signs/placement", { deviceIds, fieldProcessorId });
  orderField = (field: string, order: FieldOrder) =>
    this.ask<{ orderId: string }>("POST", `/v1/cabinets/${part(field)}/orders`, order);
  nodes = () => this.ask<{ nodes: SiteNode[] }>("GET", "/v1/nodes");
  propose = (wanted: Adjusted) => this.ask<Proposal>("POST", "/v1/adjustments", wanted);
  adjustments = (plan: string) => this.ask<Adjusted>("GET", `/v1/plans/${part(plan)}/adjustments`);
  setSign = (sign: string, value: OutputValue) =>
    this.ask<object>("PUT", `/v1/devices/${part(sign)}/override`, { value });
  releaseSign = (sign: string) => this.ask<object>("DELETE", `/v1/devices/${part(sign)}/override`);
  handOver = (toSite: string, overrideReason: string) =>
    this.ask<object>("POST", "/v1/handover", { toSite, overrideReason });
  working = (proposal: string) => this.ask<Working>("GET", `/v1/proposals/${part(proposal)}/working`);
  confirm = (proposal: string, acceptConflicts: boolean) =>
    this.ask<{ planId: string }>("POST", `/v1/proposals/${part(proposal)}/confirm`, { acceptConflicts });
  override = (proposal: string, acceptConflicts: boolean, reason: string) =>
    this.ask<{ planId: string }>("POST", `/v1/proposals/${part(proposal)}/override`, {
      acceptConflicts,
      reason,
    });
  clear = (plan: string) => this.ask<object>("DELETE", `/v1/plans/${part(plan)}`);
  close = (incident: string) => this.ask<object>("DELETE", `/v1/incidents/${part(incident)}`);
}

const part = encodeURIComponent;

/** Only the demonstration has this (spec 028, A8). */
export async function isDemo(): Promise<boolean> {
  return (await fetch("/demo")).ok;
}

export async function simulation(): Promise<Simulation> {
  const answer = await fetch("/demo/simulation", { signal: AbortSignal.timeout(5_000) });
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration does not answer.");
  return (await answer.json()) as Simulation;
}

export async function signFace(sign: string): Promise<SignFace> {
  const answer = await fetch(`/demo/signs/${part(sign)}`, { signal: AbortSignal.timeout(5_000) });
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration does not answer.");
  return (await answer.json()) as SignFace;
}

export async function setFault(name: string, fault: string, broken: boolean): Promise<void> {
  const answer = await fetch(`/demo/faults/${part(name)}/${part(fault)}`, { method: broken ? "PUT" : "DELETE" });
  if (answer.status === 409) throw new Refused(409, "", "The field processor of that sign is off, so nobody can set it there.");
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration cannot do that.");
}

export async function traffic(): Promise<Traffic> {
  const answer = await fetch("/demo/traffic", { signal: AbortSignal.timeout(5_000) });
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration does not answer.");
  return (await answer.json()) as Traffic;
}

/** `what` is a fault or something to see, and then in these lanes. */
export async function setTraffic(of: "cameras" | "loops", name: string, what: string, on: boolean, lanes: number[] = []): Promise<void> {
  const query = lanes.length > 0 ? `?lanes=${lanes.join()}` : "";
  const answer = await fetch(`/demo/${of}/${part(name)}/${part(what)}${query}`, { method: on ? "PUT" : "DELETE" });
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration cannot do that.");
}

export async function repairAll(): Promise<void> {
  const answer = await fetch("/demo/faults", { method: "DELETE" });
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration cannot do that.");
}
