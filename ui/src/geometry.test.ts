import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { type LngLat, type MapFile, at, between, exitAfter, goals, laneAt, laneOffset, lines, nearest } from "./geometry";

const file = JSON.parse(readFileSync("../data/sef/map.geojson", "utf8")) as MapFile;
const road = lines(file);
const outbound = road.get("sef-outbound")!;
const inbound = road.get("sef-inbound")!;

test("a click on the road gives the running distance there", () => {
  for (const line of road.values()) {
    const end = line.positions.at(-1)!;
    for (let position = 0; position <= end; position += 97) {
      const found = nearest(line, at(line, position).point);
      expect(found.awayM).toBeLessThan(0.01);
      // The published line folds back on itself by 15 m here, so a point has two distances.
      if (line === inbound && position > 2_540 && position < 2_947) continue;
      expect(Math.abs(found.positionM - position)).toBeLessThanOrEqual(1);
    }
  }
});

test("a click beside the road gives the nearest place", () => {
  const { point } = at(outbound, 30_000);
  // About 55 m north.
  const found = nearest(outbound, [point[0], point[1] + 0.0005]);
  expect(found.awayM).toBeGreaterThan(20);
  expect(found.awayM).toBeLessThan(56);
  expect(Math.abs(found.positionM - 30_000)).toBeLessThan(60);
});

test("the carriageways run in opposite directions", () => {
  const there = at(outbound, 20_000);
  const back = at(inbound, nearest(inbound, there.point).positionM);
  const turn = Math.abs(there.heading - back.heading);
  expect(Math.abs(turn - 180)).toBeLessThan(25);
});

test("the next exit is that of the direction of travel", () => {
  expect(exitAfter(outbound, 7_000)).toEqual({ name: "Crafers", atM: 7_518 });
  // The message sign at 9,000 m stands just after the exit to Stirling.
  expect(exitAfter(outbound, 9_000)?.name).toBe("Bridgewater");
  expect(exitAfter(inbound, 70_740)?.name).toBe("Mount Osmond");
  expect(exitAfter(inbound, 73_000)).toBeUndefined();
});

test("a heading is clockwise from north", () => {
  const start: LngLat = [138, -35];
  const heading = (east: number, north: number) => {
    const points: LngLat[] = [start, [138 + east, -35 + north]];
    return at({ corridor: "", name: "", points, positions: [0, 100], way: "", road: "", segments: [], exits: [] }, 50).heading;
  };
  expect(heading(0, 0.01)).toBeCloseTo(0);
  expect(heading(0.01, 0)).toBeCloseTo(90);
  expect(heading(0, -0.01)).toBeCloseTo(180);
  expect(heading(-0.01, 0)).toBeCloseTo(270);
});

test("places beyond the ends are at the ends", () => {
  expect(at(outbound, 1_000_000).point).toEqual(outbound.points.at(-1));
  expect(at(outbound, 0).point).toEqual(outbound.points[0]);
  const part = between(outbound, 10_000, 11_000);
  expect(nearest(outbound, part[0]!).positionM).toBe(10_000);
  expect(nearest(outbound, part.at(-1)!).positionM).toBe(11_000);
});

test("a click on a lane gives that lane and the place", () => {
  const degree = 111_320;
  for (const [line, lanes] of [
    [outbound, 3],
    [inbound, 3],
    [road.get("sef-outbound")!, 2],
  ] as const) {
    for (const position of [12_000, 20_000, 30_000, 41_000]) {
      const { point, heading } = at(line, position);
      const turn = (heading * Math.PI) / 180;
      for (let lane = 1; lane <= lanes; lane++) {
        const right = laneOffset(lane, lanes) * 3.5;
        const click: LngLat = [
          point[0] + (right * Math.cos(turn)) / (degree * Math.cos((point[1] * Math.PI) / 180)),
          point[1] - (right * Math.sin(turn)) / degree,
        ];
        const found = nearest(line, click);
        expect(laneAt(found.rightM, lanes)).toBe(lane);
        expect(Math.abs(found.positionM - position)).toBeLessThan(5);
      }
    }
  }
});

test("a road has only the lanes that it has", () => {
  expect([-3, -1, 1, 3].map((right) => laneAt(right, 2))).toEqual([1, 1, 2, 2]);
  expect([-9, -4, 0, 4, 9].map((right) => laneAt(right, 3))).toEqual([undefined, 1, 2, 3, undefined]);
  expect(laneAt(1, 1)).toBe(1);
});

// Spec 038, AC7.
const all = lines(JSON.parse(readFileSync("../data/adelaide/map.geojson", "utf8")) as MapFile);

test("each corridor of Adelaide has a name of its own", () => {
  const names = [...all.values()].map((line) => line.name);
  expect(new Set(names).size).toBe(names.length);
  expect(all.get("sef-outbound")).toMatchObject({ name: "South Eastern Freeway outbound, to Murray Bridge", way: "Outbound, to Murray Bridge" });
  expect(all.get("sx-ayliffes-road-off-ramp-northbound")?.leaves).toEqual({ corridor: "sx-northbound", atM: 19_506 });
});

test("every motorway and each of its segments can be gone to", () => {
  const found = goals(all.values());
  const named = (road: string) => found.filter((goal) => goal.road === road).map((goal) => goal.name);
  expect(named("M2 Southern Expressway")).toHaveLength(7);
  const m2 = named("M2 North-South Motorway");
  for (const part of ["Northern Expressway", "Northern Connector", "South Road Superway", "Torrens Road to River Torrens", "Regency Road to Torrens Road"]) {
    expect(m2.some((name) => name.startsWith(part))).toBe(true);
  }
  for (const goal of found) {
    for (const place of goal.places) expect(all.get(place.corridor)!.positions.at(-1)).toBeGreaterThanOrEqual(place.positionM);
  }
});
