import { expect, test } from "vitest";
import type { RoadCamera, RoadLoops, StandingAlarm } from "./api";
import { cameraState, loopsState, sight, suspected } from "./detectors";

const alarm = (kind: string, key: string, lanes: number[] = []) =>
  ({ kind, key, place: { corridor: "a", positionM: 2_000, lanes } }) as unknown as StandingAlarm;

test("an incident has the place, the lanes and the kind of what a camera sees", () => {
  const at = { corridor: "a", positionM: 2_000 };
  const of = (name: string) => suspected(alarm("camera_sees", `camera_sees/cam/${name}`, [2]));
  expect(of("collision")).toEqual({ ...at, kind: "INCIDENT_KIND_ACCIDENT", lanes: [2] });
  expect(of("stopped_vehicle")).toEqual({ ...at, kind: "INCIDENT_KIND_BREAKDOWN", lanes: [2] });
  expect(of("fallen_object")).toEqual({ ...at, kind: "INCIDENT_KIND_HAZARD", lanes: [2] });
  expect(of("something_new")?.kind).toBe("INCIDENT_KIND_HAZARD");
});

test("slow traffic blocks no lane", () => {
  expect(suspected(alarm("camera_sees", "camera_sees/cam/slow_traffic", [1, 2]))?.lanes).toEqual([]);
  expect(suspected(alarm("congestion", "congestion/loops"))?.kind).toBe("INCIDENT_KIND_QUEUE");
});

test("only what a detector saw can become an incident", () => {
  expect(suspected(alarm("camera_off", "camera_off/cam"))).toBeUndefined();
});

test("a camera that nobody hears is not known, whatever it saw last", () => {
  const detections = [{ incident: "INCIDENT_WRONG_WAY", lanes: [1, 2] }];
  const camera = (known: boolean, healthy: boolean, sees = false) =>
    cameraState({ known, camera: { healthy, detections: sees ? detections : [] } } as RoadCamera);
  expect([camera(false, true, true), camera(true, true, true), camera(true, false), camera(true, true)]).toEqual([
    "unknown",
    "sees",
    "off",
    "calm",
  ]);
  expect(sight(detections[0]!)).toBe("Wrong-way driver in lanes 1 and 2");
});

test("loops that have never measured are not broken", () => {
  const last = { vehicles: 1, speedKmh: 20, occupancyPermille: 1 };
  const state = (more: Partial<RoadLoops>) => loopsState({ silent: false, congested: false, ...more } as RoadLoops);
  expect([state({}), state({ last }), state({ last, congested: true }), state({ last, congested: true, silent: true })]).toEqual([
    "never",
    "free",
    "congested",
    "silent",
  ]);
});
