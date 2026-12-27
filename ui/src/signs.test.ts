import { expect, test } from "vitest";
import type { Device, OutputValue, Road, Slots } from "./api";
import { gantryKey } from "./RoadMap";
import { around, catalog, health, requested, without } from "./signs";

const road: Road = {
  version: "1",
  canChangeGroups: false,
  corridors: [
    {
      id: "a",
      normalKmh: 100,
      limits: [{ positionM: 500, kmh: 80 }],
      maxStepKmh: 20,
      lanes: 2,
      laneChanges: [],
      gantries: [
        {
          positionM: 600,
          speeds: [{ deviceId: "s", positionM: 600 }],
          byHand: false,
          message: "m",
          lanes: [
            { lane: 2, deviceId: "l2" },
            { lane: 1, deviceId: "l1" },
          ],
        },
        {
          positionM: 700,
          speeds: [
            { deviceId: "left", positionM: 700 },
            { deviceId: "right", positionM: 760 },
          ],
          byHand: true,
          message: "",
          lanes: [],
        },
        { positionM: 700, speeds: [{ deviceId: "alone", positionM: 700 }], byHand: true, message: "", lanes: [] },
      ],
    },
  ],
};
const signs = catalog(road);

const device = (slots: Partial<Slots>, output: OutputValue, rest = {}): Device => ({
  report: { deviceId: "l1", output, faulty: false, slots: { plans: [], unknown: false, ...slots }, ...rest },
  silent: false,
});
const plan = (planId: string, value: OutputValue, distanceM = 0) => ({ claim: { planId, priority: 0, distanceM }, value });

test("every sign is found with its lane and its usual limit", () => {
  expect([...signs.keys()]).toEqual(["l1", "l2", "s", "m", "left", "right", "alone"]);
  expect(signs.get("l2")).toMatchObject({ kind: "lane", lane: 2, normalKmh: 80 });
});

test("speed signs that act together are still signs of their own, each at its place", () => {
  expect(signs.get("left")).toMatchObject({ positionM: 700, group: ["left", "right"], byHand: true });
  expect(signs.get("right")).toMatchObject({ positionM: 760, group: ["left", "right"] });
  expect(signs.get("s")!.group).toEqual(["s"]);
  expect(signs.get("l1")!.group).toEqual([]);
  expect(around(signs, signs.get("right")!).map((sign) => sign.id)).toEqual(["left", "alone", "s"]);
  const keys = road.corridors[0]!.gantries.map((gantry) => gantryKey("a", gantry));
  expect(new Set(keys).size).toBe(3);
});

test("an operator outranks every plan, and somebody at the cabinet outranks an operator", () => {
  const plans = [plan("p", { lane: "LANE_STATE_CLOSED" })];
  const operator = { speedKmh: 60 };
  const sign = signs.get("l1");
  const by = (slots: Partial<Slots>) => requested(device(slots, {}), sign);
  expect(by({ plans, operator })).toEqual({ value: operator, by: "operator" });
  expect(by({ plans, operator, localMaintenance: { speedKmh: 40 } }).by).toBe("cabinet");
  expect(by({})).toEqual({ value: { speedKmh: 80 }, by: "nobody" });
});

test("a sign that a plan lets go shows what the algorithm wants, and its usual value only then", () => {
  const sign = signs.get("l1");
  const plans = [plan("p", { speedKmh: 40 })];
  expect(without(device({ plans, algorithm: { speedKmh: 60 } }, {}), sign)).toEqual({ speedKmh: 60 });
  expect(without(device({ plans, localFallback: { speedKmh: 70 } }, {}), sign)).toEqual({ speedKmh: 70 });
  expect(without(device({ plans }, {}), sign)).toEqual({ speedKmh: 80 });
  expect(without(undefined, signs.get("m"))).toEqual({ text: "" });
});

test("closed beats an arrow, which beats the lowest speed", () => {
  const slow = plan("a", { speedKmh: 60 });
  const slower = plan("b", { speedKmh: 40 });
  const arrow = plan("c", { lane: "LANE_STATE_MERGE_LEFT" });
  const closed = plan("d", { lane: "LANE_STATE_CLOSED" });
  const wins = (...plans: (typeof slow)[]) => requested(device({ plans }, {}), signs.get("l1")).value;
  expect(wins(slow, slower)).toEqual({ speedKmh: 40 });
  expect(wins(slow, slower, arrow)).toEqual(arrow.value);
  expect(wins(arrow, slow, closed)).toEqual(closed.value);
});

test("a sign that does not show what is wanted of it is not in order", () => {
  const sign = signs.get("l1");
  expect(health(device({}, { speedKmh: 80 }), sign)).toBe("ok");
  expect(health(device({ operator: { speedKmh: 40 } }, { speedKmh: 80 }), sign)).toBe("changing");
  expect(health(device({}, { speedKmh: 80 }, { faulty: true }), sign)).toBe("fault");
  expect(health(undefined, sign)).toBe("silent");
});
