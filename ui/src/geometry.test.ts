import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { type LngLat, type MapFile, at, between, lines, nearest } from "./geometry";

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

test("a heading is clockwise from north", () => {
  const start: LngLat = [138, -35];
  const heading = (east: number, north: number) => {
    const points: LngLat[] = [start, [138 + east, -35 + north]];
    return at({ corridor: "", name: "", points, positions: [0, 100] }, 50).heading;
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
