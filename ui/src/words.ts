// What the platform says, in words for an operator.

import type { Corridor, Gantry, IncidentKind, OutputValue, SignInfo, SignsPlaced, WorkedSign } from "./api";

export const KINDS: [IncidentKind, string][] = [
  ["INCIDENT_KIND_ACCIDENT", "Collision"],
  ["INCIDENT_KIND_BREAKDOWN", "Breakdown"],
  ["INCIDENT_KIND_ROADWORKS", "Roadworks"],
  ["INCIDENT_KIND_QUEUE", "Congestion"],
  ["INCIDENT_KIND_HAZARD", "Hazard"],
];

export const kindName = (kind: IncidentKind) => KINDS.find(([k]) => k === kind)?.[1] ?? "Incident";

export function lanesBlocked(lanes: number[], of: number): string {
  if (lanes.length === 0) return "no lane blocked";
  if (lanes.length === of) return "road closed";
  return `lane${lanes.length > 1 ? "s" : ""} ${lanes.join(" and ")} blocked`;
}

export function distance(metres: number): string {
  return metres < 1_000 ? `${metres} m` : `${(metres / 1_000).toFixed(metres < 10_000 ? 2 : 1)} km`;
}

/** Why a sign shows what is proposed, or has no part in it (spec 032, A6). `exit` is the one that traffic comes to next. */
export function why(sign: WorkedSign, value: OutputValue | undefined, on: Corridor | undefined, exit?: string): string {
  const kmh = value?.speedKmh;
  switch (sign.reason) {
    case "at_incident":
      return `The limit at the incident: ${kmh} km/h`;
    case "step_above":
      return kmh !== undefined && kmh < sign.kmh + (on?.maxStepKmh ?? 20)
        ? `Next is ${sign.kmh}, and the usual limit here is ${kmh}`
        : `Next is ${sign.kmh}: one step of ${on?.maxStepKmh ?? 20} up`;
    case "held_low":
      return "Kept low, because another plan has a low limit further on";
    case "closes_lane":
      return `Closes lane ${sign.lane}`;
    case "leaves_lane":
      return `Moves traffic out of lane ${sign.lane}`;
    case "words":
      return "Tells drivers what is ahead";
    case "diverts":
      return `Sends traffic off at ${exit ?? "the next exit"}`;
    case "out_of_use":
      return "Does not work, so it is passed over";
    case "too_far":
      return `Further than ${distance(on?.maxDistanceM ?? 0)}, so not used`;
    case "by_hand":
      return "Set by you";
    case "left_out":
      return "Left out by you";
    case "normal":
      return kmh === undefined
        ? `Keeps its usual limit of ${sign.kmh}: traffic slows down after it`
        : `Back to the usual limit of ${sign.kmh}`;
    default:
      return sign.reason;
  }
}

/** Of the places before an incident, in the direction of travel, those worth showing: from two before the first that a plan
 * does something with, or that it cannot use. Those further back only keep what they show (spec 038, A13). */
export function worthShowing<T extends { worked: WorkedSign[] }>(places: T[], used: (sign: string) => boolean): T[] {
  const idle = ({ worked }: T) =>
    worked.every((sign) => !used(sign.deviceId) && ["normal", "too_far"].includes(sign.reason));
  const first = places.findIndex((place) => !idle(place));
  return places.slice(Math.max(0, (first < 0 ? places.length : first) - 2));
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
  [...gantry.speeds.map((sign) => sign.deviceId), gantry.message, ...gantry.lanes.map((lane) => lane.deviceId)].filter(
    (id) => id !== "",
  );

export function said(value: OutputValue | null | undefined): string {
  if (value?.speedKmh !== undefined) return `${value.speedKmh} km/h`;
  switch (value?.lane) {
    case "LANE_STATE_CLOSED":
      return "Closed (X)";
    case "LANE_STATE_MERGE_LEFT":
      return "Merge left";
    case "LANE_STATE_MERGE_RIGHT":
      return "Merge right";
    case "LANE_STATE_OPEN":
      return "Open";
  }
  return value?.text?.replaceAll("\n", " / ") || "Blank";
}

/** A length of time, roughly. */
export function lasting(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1_000));
  if (s < 2) return "now";
  if (s < 90) return `${s} s ago`;
  if (s < 5_400) return `${Math.round(s / 60)} min ago`;
  return `${Math.round(s / 3_600)} h ago`;
}

/** Memory or storage, as people read it. */
export function size(bytes: string | number): string {
  const mb = Number(bytes) / 2 ** 20;
  if (mb >= 1_024) return `${(mb / 1_024).toFixed(1)} GB`;
  return `${mb >= 10 ? Math.round(mb) : mb.toFixed(1)} MB`;
}

export function percent(permille: number): string {
  return `${permille >= 100 ? Math.round(permille / 10) : (permille / 10).toFixed(1)}%`;
}

/** How long something has lasted. */
export function span(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1_000));
  if (s < 90) return `${s} s`;
  if (s < 5_400) return `${Math.round(s / 60)} min`;
  if (s < 172_800) return `${Math.round(s / 3_600)} h`;
  return `${Math.round(s / 86_400)} days`;
}

/** How big a sign is, as its driver says. */
export function linkSize({ rows, columns, characters }: NonNullable<SignInfo["link"]>): string {
  if (!rows || !columns) return "";
  return characters ? `${rows} lines of ${columns} characters` : `${columns} × ${rows} pixels`;
}

/** What came of moving signs. The signs that were refused for the same reason are told together. */
export function placed({ deviceIds, refused }: SignsPlaced): string {
  const reasons = new Map<string, string[]>();
  for (const { deviceId, reason } of refused) reasons.set(reason, [...(reasons.get(reason) ?? []), deviceId]);
  const count = deviceIds.length;
  const moves = count === 0 ? "" : count === 1 ? `${deviceIds[0]} moves.` : `${count} signs move.`;
  const stays = [...reasons].map(([reason, ids]) => `Not moved: ${ids.join(", ")}: ${reason}.`);
  return [moves, ...stays].filter(Boolean).join(" ");
}
