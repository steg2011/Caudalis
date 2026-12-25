// The operator API (spec 008) as protobuf JSON: what this interface uses of it. The messages are
// in crates/proto/proto/caudalis/api/v1/api.proto.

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
  | "INCIDENT_KIND_QUEUE";

export interface NodeStatus {
  nodeId: string;
  ready: boolean;
  inControl: boolean;
  siteInControl: string;
}

export interface Device {
  report?: { deviceId: string; output?: OutputValue; faulty: boolean };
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

export interface Plan {
  plan?: { planId: string; incidentId: string; signs: { deviceId: string }[] };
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

export interface Gantry {
  positionM: number;
  speed: string;
  message: string;
  lanes: { lane: number; deviceId: string }[];
}

export interface Corridor {
  id: string;
  normalKmh: number;
  limits: { positionM: number; kmh: number }[];
  maxStepKmh: number;
  lanes: number;
  maxDistanceM?: number;
  gantries: Gantry[];
  joins?: { lengthM: number; corridor: string; positionM: number };
}

export interface Road {
  version: string;
  corridors: Corridor[];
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
  road = () => this.ask<Road>("GET", "/v1/road");
  propose = (incident: ReportIncident) => this.ask<Proposal>("POST", "/v1/incidents", incident);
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

export async function setFailed(sign: string, failed: boolean): Promise<void> {
  const answer = await fetch(`/demo/failed/${part(sign)}`, { method: failed ? "PUT" : "DELETE" });
  if (!answer.ok) throw new Refused(answer.status, "", "The demonstration does not know that sign.");
}
