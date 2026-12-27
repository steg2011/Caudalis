// What cameras see and road loops measure, in words, and what an operator makes of it (spec 045).

import type { Camera, IncidentKind, RoadCamera, RoadLoops, StandingAlarm } from "./api";

/** The name in the key of an alarm, what it is called, and the kind of incident that it would be. */
const SIGHTS: Record<string, [string, IncidentKind]> = {
  collision: ["Collision", "INCIDENT_KIND_ACCIDENT"],
  stopped_vehicle: ["Stopped vehicle", "INCIDENT_KIND_BREAKDOWN"],
  wrong_way: ["Wrong-way driver", "INCIDENT_KIND_HAZARD"],
  pedestrian: ["Person on the road", "INCIDENT_KIND_HAZARD"],
  fallen_object: ["Object on the road", "INCIDENT_KIND_HAZARD"],
  fire: ["Fire or smoke", "INCIDENT_KIND_HAZARD"],
  congestion: ["Congestion", "INCIDENT_KIND_QUEUE"],
  slow_traffic: ["Slow traffic", "INCIDENT_KIND_QUEUE"],
};

const short = (incident: string) => incident.replace(/^INCIDENT_/, "").toLowerCase();

/** What a camera saw, from the key of its alarm, such as `camera_sees/CAM/wrong_way`. */
export const sightOf = (key: string): string | undefined => SIGHTS[key.split("/").at(-1) ?? ""]?.[0];

/** Such as "Stopped vehicle in lane 2". */
export function sight({ incident, lanes }: Camera["detections"][number]): string {
  const name = SIGHTS[short(incident)]?.[0] ?? "Something";
  return lanes.length > 0 ? `${name} in lane${lanes.length > 1 ? "s" : ""} ${lanes.join(" and ")}` : name;
}

export type CameraState = "sees" | "calm" | "off" | "unknown";

export const cameraState = ({ camera, known }: RoadCamera): CameraState =>
  !known ? "unknown" : camera.detections.length > 0 ? "sees" : camera.healthy ? "calm" : "off";

export const CAMERA_STATES: Record<CameraState, string> = {
  sees: "Sees something",
  calm: "Sees nothing",
  off: "No picture",
  unknown: "Not known",
};

export type LoopsState = "congested" | "free" | "silent" | "never";

export const loopsState = ({ last, silent, congested }: RoadLoops): LoopsState =>
  !last ? "never" : silent ? "silent" : congested ? "congested" : "free";

export const LOOPS_STATES: Record<LoopsState, string> = {
  congested: "Congestion",
  free: "Flows",
  silent: "Measures nothing",
  never: "Never measured",
};

/** An incident that somebody can make of what a detector says. */
export interface Suspected {
  corridor: string;
  positionM: number;
  kind: IncidentKind;
  /** Slow traffic blocks no lane. */
  lanes: number[];
}

export function suspected(alarm: StandingAlarm): Suspected | undefined {
  if (!alarm.place || !["camera_sees", "congestion"].includes(alarm.kind)) return undefined;
  const name = alarm.kind === "congestion" ? "congestion" : (alarm.key.split("/").at(-1) ?? "");
  const kind = SIGHTS[name]?.[1] ?? "INCIDENT_KIND_HAZARD";
  const { corridor, positionM, lanes } = alarm.place;
  return { corridor, positionM, kind, lanes: kind === "INCIDENT_KIND_QUEUE" ? [] : lanes };
}
