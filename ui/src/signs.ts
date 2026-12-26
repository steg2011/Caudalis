// What there is to know about a sign: where it is, what is wanted of it and by whom.

import type { Corridor, Device, OutputValue, PlanValue, Road } from "./api";
import { normalAt } from "./words";

export type Kind = "speed" | "lane" | "message";

export interface Sign {
  id: string;
  kind: Kind;
  corridor: Corridor;
  positionM: number;
  /** Of a sign over a lane. */
  lane?: number;
  /** The usual limit there. */
  normalKmh: number;
}

export const KIND_NAMES: Record<Kind, string> = {
  lane: "Lane sign",
  speed: "Speed sign",
  message: "Message sign",
};

export function catalog(road: Road | undefined): Map<string, Sign> {
  const signs = new Map<string, Sign>();
  for (const corridor of road?.corridors ?? []) {
    for (const { positionM, speed, message, lanes } of corridor.gantries) {
      const at = { corridor, positionM, normalKmh: normalAt(corridor, positionM) };
      for (const { lane, deviceId } of [...lanes].sort((a, b) => a.lane - b.lane)) {
        signs.set(deviceId, { id: deviceId, kind: "lane", lane, ...at });
      }
      if (speed) signs.set(speed, { id: speed, kind: "speed", ...at });
      if (message) signs.set(message, { id: message, kind: "message", ...at });
    }
  }
  return signs;
}

/** The other speed signs at the same place, which traffic reads together with this one (spec 035). */
export const beside = (signs: Map<string, Sign>, sign: Sign): string[] =>
  sign.kind !== "speed"
    ? []
    : [...signs.values()]
        .filter((s) => s.kind === "speed" && s.id !== sign.id && s.corridor === sign.corridor && s.positionM === sign.positionM)
        .map((s) => s.id);

/** What a sign shows if nobody wants anything of it. */
export const usual = (sign: Sign | undefined): OutputValue =>
  !sign || sign.kind === "message" ? { text: "" } : { speedKmh: sign.normalKmh };

/** Which of the plans on a sign wins (ADR 0018): closed, an arrow, the lowest speed, open. Text and arrows go
 * by priority, and then by distance. */
function strongest(plans: PlanValue[]): PlanValue | undefined {
  const told = plans.filter((plan) => plan.value && !plan.value.blank);
  if (told.length === 0) return plans[0];
  const rank = ({ value }: PlanValue) =>
    value?.lane === "LANE_STATE_CLOSED" ? 0 : value?.lane?.includes("MERGE") ? 1 : value?.speedKmh !== undefined ? 2 : 3;
  return [...told].sort(
    (a, b) =>
      rank(a) - rank(b) ||
      (a.value?.speedKmh ?? 0) - (b.value?.speedKmh ?? 0) ||
      (b.claim?.priority ?? 0) - (a.claim?.priority ?? 0) ||
      (a.claim?.distanceM ?? 0) - (b.claim?.distanceM ?? 0),
  )[0];
}

export type By = "cabinet" | "operator" | "plan" | "algorithm" | "fallback" | "nobody" | "unknown";

export const BY_NAMES: Record<By, string> = {
  cabinet: "Set at the cabinet",
  operator: "Operator",
  plan: "Plan",
  algorithm: "Automatic",
  fallback: "Fallback",
  nobody: "Usual",
  unknown: "Waits for a site",
};

/** What a sign should show and who wants it, the strongest first (INV-10). */
export function requested(device: Device | undefined, sign: Sign | undefined): { value?: OutputValue; by: By } {
  const slots = device?.report?.slots;
  if (slots?.localMaintenance) return { value: slots.localMaintenance, by: "cabinet" };
  if (slots?.operator) return { value: slots.operator, by: "operator" };
  const plan = strongest(slots?.plans ?? []);
  if (plan) return { value: plan.value, by: "plan" };
  if (slots?.algorithm) return { value: slots.algorithm, by: "algorithm" };
  if (slots?.localFallback) return { value: slots.localFallback, by: "fallback" };
  if (!slots || slots.unknown) return { value: { blank: {} }, by: "unknown" };
  return { value: usual(sign), by: "nobody" };
}

export const same = (a: OutputValue | null | undefined, b: OutputValue | null | undefined) =>
  a?.speedKmh === b?.speedKmh &&
  a?.lane === b?.lane &&
  (a?.text ?? "") === (b?.text ?? "") &&
  Boolean(a?.blank) === Boolean(b?.blank);

export type Health = "ok" | "changing" | "refuses" | "fault" | "silent";

export const HEALTH_NAMES: Record<Health, string> = {
  ok: "OK",
  changing: "Not yet as requested",
  refuses: "Refuses",
  fault: "Fault",
  silent: "Not heard",
};

export function health(device: Device | undefined, sign: Sign | undefined): Health {
  if (!device?.report || device.silent) return "silent";
  if (device.report.faulty) return "fault";
  if (device.report.refusal) return "refuses";
  return same(device.report.output, requested(device, sign).value) ? "ok" : "changing";
}
