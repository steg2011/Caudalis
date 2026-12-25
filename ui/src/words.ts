// What the platform says, in words for an operator.

import type { Corridor, Gantry, IncidentKind, OutputValue, WorkedSign } from "./api";

export const KINDS: [IncidentKind, string][] = [
  ["INCIDENT_KIND_ACCIDENT", "Accident"],
  ["INCIDENT_KIND_BREAKDOWN", "Breakdown"],
  ["INCIDENT_KIND_ROADWORKS", "Roadworks"],
  ["INCIDENT_KIND_QUEUE", "Queue"],
];

export const kindName = (kind: IncidentKind) => KINDS.find(([k]) => k === kind)?.[1] ?? "Incident";

/** Lane 1 is the leftmost. */
export function laneName(lane: number, of: number): string {
  if (of <= 1) return "Lane";
  if (lane === 1) return "Left";
  if (lane === of) return "Right";
  return of === 3 ? "Middle" : `Lane ${lane}`;
}

export function lanesBlocked(lanes: number[], of: number): string {
  if (lanes.length === 0) return "no lane blocked";
  if (lanes.length === of) return of === 1 ? "lane blocked" : "all lanes blocked";
  const names = lanes.map((lane) => laneName(lane, of).toLowerCase()).join(" and ");
  if (names.includes("lane")) return `${names} blocked`;
  return `${names} lane${lanes.length > 1 ? "s" : ""} blocked`;
}

export function distance(metres: number): string {
  return metres < 1_000 ? `${metres} m` : `${(metres / 1_000).toFixed(metres < 10_000 ? 2 : 1)} km`;
}

/** Why a sign shows what is proposed, or has no part in it (spec 032, A6). */
export function why(sign: WorkedSign, value: OutputValue | undefined, on: Corridor | undefined): string {
  const lane = laneName(sign.lane, on?.lanes ?? 3).toLowerCase();
  const kmh = value?.speedKmh;
  switch (sign.reason) {
    case "at_incident":
      return `First limit before the incident: ${kmh} km/h`;
    case "step_above":
      return kmh !== undefined && kmh < sign.kmh + (on?.maxStepKmh ?? 20)
        ? `The next sign has ${sign.kmh}, and the usual limit here is ${kmh}`
        : `The next sign has ${sign.kmh}: one step of ${on?.maxStepKmh ?? 20} up`;
    case "held_low":
      return "Kept low, because another plan has a low limit further on";
    case "closes_lane":
      return `Closes the ${lane} lane`;
    case "leaves_lane":
      return `Moves traffic out of the ${lane} lane`;
    case "words":
      return "Tells drivers what is ahead";
    case "out_of_use":
      return "Does not work, so it is passed over";
    case "too_far":
      return `Further than ${distance(on?.maxDistanceM ?? 0)}, so not used`;
    case "normal":
      return kmh === undefined
        ? `Keeps its usual limit of ${sign.kmh}: traffic slows down after it`
        : `Back to the usual limit of ${sign.kmh}`;
    default:
      return sign.reason;
  }
}

/** What the platform says, with the names of roads instead of their IDs. */
export function named(detail: string, names: Iterable<[string, string]>): string {
  const longestFirst = [...names].sort(([a], [b]) => b.length - a.length);
  return longestFirst.reduce((text, [id, name]) => text.replaceAll(id, name), detail);
}

export const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

export function conflictText(kind: string, sign: string, other: string): string {
  if (kind === "opposing_arrows") return `The arrows of ${sign} and ${other} point at each other`;
  if (kind === "arrow_into_closed_lane") return `${sign} sends traffic into the lane that ${other} closes`;
  return `${sign} contradicts ${other}`;
}

export function normalAt(corridor: Corridor, positionM: number): number {
  let kmh = corridor.normalKmh;
  for (const limit of corridor.limits) if (limit.positionM <= positionM) kmh = limit.kmh;
  return kmh;
}

export const signsOf = (gantry: Gantry): string[] =>
  [gantry.speed, gantry.message, ...gantry.lanes.map((lane) => lane.deviceId)].filter((id) => id !== "");
