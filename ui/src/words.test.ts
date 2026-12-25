import { expect, test } from "vitest";
import type { Corridor, WorkedSign } from "./api";
import { lanesBlocked, named, normalAt, why } from "./words";

const road: Corridor = {
  id: "a",
  normalKmh: 60,
  limits: [
    { positionM: 500, kmh: 100 },
    { positionM: 900, kmh: 90 },
  ],
  maxStepKmh: 20,
  lanes: 3,
  gantries: [],
};

test("lanes are named as drivers see them", () => {
  expect(lanesBlocked([1], 3)).toBe("left lane blocked");
  expect(lanesBlocked([2, 3], 3)).toBe("middle and right lanes blocked");
  expect(lanesBlocked([1, 2, 3], 3)).toBe("all lanes blocked");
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

test("each limit says how it came about", () => {
  const sign: WorkedSign = { deviceId: "s", corridor: "a", positionM: 0, distanceM: 0, reason: "step_above", kmh: 40, lane: 1 };
  expect(why(sign, { speedKmh: 60 }, road)).toBe("The next sign has 40: one step of 20 up");
  expect(why({ ...sign, kmh: 80 }, { speedKmh: 90 }, road)).toBe("The next sign has 80, and the usual limit here is 90");
  expect(why({ ...sign, reason: "closes_lane" }, { lane: "LANE_STATE_CLOSED" }, road)).toBe("Closes the left lane");
  expect(why({ ...sign, reason: "normal", kmh: 60 }, undefined, road)).toContain("usual limit of 60");
});
