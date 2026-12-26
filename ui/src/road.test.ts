import { expect, test } from "vitest";
import type { Layout, RoadAnswer } from "./api";
import { laneAlong, lanesAt, roadOf, stretches } from "./road";

const alone = (speed: string, positionM: number) => ({ positionM, speed, message: "", lanes: [] });
const answer: RoadAnswer = {
  version: "4",
  corridors: [
    {
      id: "a",
      normalKmh: 100,
      limits: [],
      maxStepKmh: 20,
      lanes: 3,
      gantries: [alone("s1", 100), alone("s2", 100), alone("s3", 900), { ...alone("", 950), message: "m" }],
    },
  ],
};
const layout: Layout = {
  version: "4",
  canChangeGroups: true,
  corridors: [
    {
      id: "a",
      // The left lane ends at 500, and at 800 another begins on the right.
      laneChanges: [
        { positionM: 500, lanes: 2, onLeft: true },
        { positionM: 800, lanes: 3, onLeft: false },
      ],
      groups: [
        { positionM: 100, byHand: false, signs: [{ deviceId: "s1", positionM: 100 }, { deviceId: "s2", positionM: 160 }] },
        { positionM: 900, byHand: true, signs: [{ deviceId: "s3", positionM: 900 }] },
      ],
    },
  ],
};
const road = roadOf(answer, layout);
const corridor = road.corridors[0]!;

test("speed signs that act together are one place", () => {
  expect(road.canChangeGroups).toBe(true);
  const places = corridor.gantries.map((g) => [g.positionM, g.speeds.map((s) => s.deviceId).join("+"), g.byHand, g.message]);
  expect(places).toEqual([
    [100, "s1+s2", false, ""],
    [900, "s3", true, ""],
    [950, "", false, "m"],
  ]);
});

test("each place has the lanes of the real road", () => {
  expect([0, 499, 500, 799, 800].map((at) => lanesAt(corridor, at))).toEqual([3, 3, 2, 2, 3]);
  expect(stretches(corridor, 0, 1_000)).toEqual([
    { fromM: 0, toM: 500, lanes: 3 },
    { fromM: 500, toM: 800, lanes: 2 },
    { fromM: 800, toM: 1_000, lanes: 3 },
  ]);
  expect(stretches(corridor, 500, 700)).toEqual([{ fromM: 500, toM: 700, lanes: 2 }]);
});

test("a lane keeps its place on the road where its number changes", () => {
  expect([1, 2, 3].map((lane) => laneAlong(corridor, lane, 100, 600))).toEqual([1, 1, 2]);
  expect([1, 2].map((lane) => laneAlong(corridor, lane, 600, 100))).toEqual([2, 3]);
  expect([1, 2, 3].map((lane) => laneAlong(corridor, lane, 100, 900))).toEqual([1, 1, 2]);
  expect([1, 2, 3].map((lane) => laneAlong(corridor, lane, 900, 100))).toEqual([2, 3, 3]);
});
