import { expect, test } from "vitest";
import type { Corridor, WorkedSign } from "./api";
import { lanesBlocked, named, normalAt, why, worthShowing } from "./words";

const road: Corridor = {
  id: "a",
  normalKmh: 60,
  limits: [
    { positionM: 500, kmh: 100 },
    { positionM: 900, kmh: 90 },
  ],
  maxStepKmh: 20,
  lanes: 3,
  laneChanges: [],
  gantries: [],
};

test("lanes are named as drivers see them", () => {
  expect(lanesBlocked([1], 3)).toBe("lane 1 blocked");
  expect(lanesBlocked([2, 3], 3)).toBe("lanes 2 and 3 blocked");
  expect(lanesBlocked([1, 2, 3], 3)).toBe("road closed");
  expect(lanesBlocked([1], 1)).toBe("road closed");
  expect(lanesBlocked([2], 4)).toBe("lane 2 blocked");
  expect(lanesBlocked([], 3)).toBe("no lane blocked");
});

test("a road has its name in a warning, also if another ID begins with its ID", () => {
  const names: [string, string][] = [
    ["sef-in", "Inbound"],
    ["sef-in-ramp", "The ramp"],
  ];
  expect(named("sef-in-ramp joins sef-in", names)).toBe("The ramp joins Inbound");
});

test("the usual limit is that of the place", () => {
  expect([0, 499, 500, 899, 900].map((at) => normalAt(road, at))).toEqual([60, 60, 100, 100, 90]);
});

test("a message sign says at which exit traffic leaves", () => {
  const sign: WorkedSign = { deviceId: "m", corridor: "a", positionM: 0, distanceM: 0, reason: "diverts", kmh: 0, lane: 0 };
  const value = { text: "COLLISION AHEAD EXIT NOW" };
  expect(why(sign, value, road, "Crafers")).toBe("Sends traffic off at Crafers");
  expect(why(sign, value, road)).toBe("Sends traffic off at the next exit");
});

test("each limit says how it came about", () => {
  const sign: WorkedSign = { deviceId: "s", corridor: "a", positionM: 0, distanceM: 0, reason: "step_above", kmh: 40, lane: 1 };
  expect(why(sign, { speedKmh: 60 }, road)).toBe("Next is 40: one step of 20 up");
  expect(why({ ...sign, kmh: 80 }, { speedKmh: 90 }, road)).toBe("Next is 80, and the usual limit here is 90");
  expect(why({ ...sign, reason: "closes_lane" }, { lane: "LANE_STATE_CLOSED" }, road)).toBe("Closes lane 1");
  expect(why({ ...sign, reason: "normal", kmh: 60 }, undefined, road)).toContain("usual limit of 60");
});

test("signs far before an incident that keep what they show are left out", () => {
  const place = (deviceId: string, reason: string) => ({
    worked: [{ deviceId, reason, corridor: "a", positionM: 0, distanceM: 0, kmh: 110, lane: 0 }],
  });
  const places = [place("s1", "normal"), place("s2", "too_far"), place("s3", "normal"), place("s4", "step_above"), place("s5", "normal")];
  const shown = (used: string[]) => worthShowing(places, (sign) => used.includes(sign)).map((p) => p.worked[0]!.deviceId);
  expect(shown(["s4"])).toEqual(["s2", "s3", "s4", "s5"]);
  // Set by hand, whatever the reason was.
  expect(shown(["s1", "s4"])).toHaveLength(5);
  const broken = [...places.slice(0, 3), place("s9", "out_of_use"), place("s5", "normal")];
  expect(worthShowing(broken, () => false).map((p) => p.worked[0]!.deviceId)).toEqual(["s2", "s3", "s9", "s5"]);
  expect(worthShowing(places.slice(0, 3), () => false)).toHaveLength(2);
});
