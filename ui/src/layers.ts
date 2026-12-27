// What the map shows of the many devices along the road (spec 046, A8).

import type { Gantry } from "./api";
import { signsOf } from "./words";

export type Layer = "speed" | "lane" | "message" | "camera" | "loops" | "busy";
export type Layers = Record<Layer, boolean>;

/** `busy` is only what shows, sees or misses something, and the others are what there is to see. */
export const ALL: Layers = { speed: true, lane: true, message: true, camera: true, loops: true, busy: false };

export const LAYER_NAMES: [Exclude<Layer, "busy">, string][] = [
  ["speed", "Speed signs"],
  ["lane", "Lane signs"],
  ["message", "Message signs"],
  ["camera", "Cameras"],
  ["loops", "Road loops"],
];

export const isFiltered = (layers: Layers) => Object.entries(ALL).some(([layer, on]) => layers[layer as Layer] !== on);

/** The signs of a place that the map shows. `must` are always there: those of the plan that somebody looks at, those that an
 * operator has set, and those that are selected. `busy` have something on them, or do not work. */
export function shownOf(gantry: Gantry, layers: Layers, must: (sign: string) => boolean, busy: (sign: string) => boolean): Gantry | undefined {
  const keeps = (layer: Layer, ids: string[]) => ids.some(must) || (layers[layer] && (!layers.busy || ids.some(busy)));
  const shown: Gantry = {
    ...gantry,
    speeds: keeps("speed", gantry.speeds.map((sign) => sign.deviceId)) ? gantry.speeds : [],
    message: keeps("message", [gantry.message]) ? gantry.message : "",
    lanes: keeps("lane", gantry.lanes.map((sign) => sign.deviceId)) ? gantry.lanes : [],
  };
  return signsOf(shown).length > 0 ? shown : undefined;
}
