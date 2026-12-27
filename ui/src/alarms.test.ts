import { expect, test } from "vitest";
import { called, inOrder, placesOf, titled, where } from "./alarms";
import type { Corridor, StandingAlarm } from "./api";
import type { Sign } from "./signs";

const alarm = (key: string, more: Partial<StandingAlarm> = {}): StandingAlarm => ({
  key,
  kind: "sign_dark",
  priority: "PRIORITY_MEDIUM",
  detail: "",
  deviceIds: [],
  planId: "",
  sinceMs: "1000",
  endedMs: "0",
  times: 1,
  ...more,
});

test("the most urgent comes first, and what nobody has seen before what somebody has", () => {
  const acknowledged = { operator: "kim", atMs: "1" };
  const all = [
    alarm("seen, newest", { acknowledged, sinceMs: "9000" }),
    alarm("older"),
    alarm("newer", { sinceMs: "2000" }),
    alarm("urgent", { priority: "PRIORITY_CRITICAL", acknowledged, sinceMs: "1" }),
  ];
  expect(inOrder(all).map((a) => a.key)).toEqual(["urgent", "newer", "older", "seen, newest"]);
});

test("an alarm is where its signs are, unless it says so itself", () => {
  const corridor = (id: string) => ({ id }) as Corridor;
  const sign = (id: string, on: string, positionM: number): [string, Sign] => [
    id,
    { id, corridor: corridor(on), positionM } as Sign,
  ];
  const signs = new Map([sign("s1", "a", 500), sign("s2", "a", 1_500), sign("s3", "b", 100), sign("s4", "c", 0)]);
  const at = (more: Partial<StandingAlarm>) => where(placesOf(alarm("x", more), signs), (id) => `Road ${id}`);
  expect(at({ deviceIds: ["s1"] })).toBe("Road a, 500 m");
  expect(at({ deviceIds: ["s1", "s2", "gone"] })).toBe("Road a, 500 m to 1.50 km");
  expect(at({ deviceIds: ["s1", "s3"] })).toBe("Road a, 500 m; Road b, 100 m");
  expect(at({ deviceIds: ["s1", "s3", "s4"] })).toBe("Road a and 2 other roads");
  expect(at({ deviceIds: ["s1"], place: { corridor: "b", positionM: 700, lanes: [1, 2] } })).toBe("Road b, 700 m, lane 1 and 2");
  expect(at({})).toBe("");
});

test("every kind has a name", () => {
  expect(called("field_silent")).toBe("Field processor not heard");
  expect(called("something_new")).toBe("Something new");
  expect(titled(alarm("camera_sees/cam/wrong_way", { kind: "camera_sees" }))).toBe("Wrong-way driver");
  expect(titled(alarm("camera_sees/cam/new_thing", { kind: "camera_sees" }))).toBe("Seen by a camera");
});
