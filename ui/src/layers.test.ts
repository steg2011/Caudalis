import { expect, test } from "vitest";
import type { Gantry } from "./api";
import { oneOf } from "./faces";
import { ALL, isFiltered, shownOf } from "./layers";
import { signsOf } from "./words";

const gantry: Gantry = {
  positionM: 100,
  speeds: [
    { deviceId: "s1", positionM: 100 },
    { deviceId: "s2", positionM: 100 },
  ],
  byHand: false,
  message: "m",
  lanes: [{ lane: 1, deviceId: "l1" }],
};
const no = () => false;
const shown = (layers: Partial<typeof ALL>, must: (id: string) => boolean = no, busy: (id: string) => boolean = no) => {
  const left = shownOf(gantry, { ...ALL, ...layers }, must, busy);
  return left ? signsOf(left) : [];
};

test("the map shows the kinds that somebody chose", () => {
  expect(shown({})).toEqual(["s1", "s2", "m", "l1"]);
  expect(shown({ speed: false, message: false })).toEqual(["l1"]);
  expect(shown({ speed: false, message: false, lane: false })).toEqual([]);
  expect(isFiltered(ALL)).toBe(false);
  expect(isFiltered({ ...ALL, loops: false })).toBe(true);
});

test("the map can show only signs with something on them", () => {
  expect(shown({ busy: true })).toEqual([]);
  expect(shown({ busy: true }, no, (id) => id === "s2")).toEqual(["s1", "s2"]);
  expect(shown({ busy: true, speed: false }, no, (id) => id === "s2")).toEqual([]);
});

test("what an operator has to see is always there", () => {
  expect(shown({ busy: true, message: false }, (id) => id === "m")).toEqual(["m"]);
});

test("signs that act together are one, and it says if they differ", () => {
  const values: Record<string, number> = { a: 60, b: 60, c: 40 };
  const signs = (id: string) => ({ value: { speedKmh: values[id] }, dark: false, ...(id === "c" && { held: true, by: "hand" as const }) });
  expect(oneOf(["a", "b"], signs)).toEqual({ id: "a + b", shown: signs("a"), differ: false });
  expect(oneOf(["a", "c"], signs)).toEqual({ id: "a + c", shown: signs("c"), differ: true });
  const broken = (id: string) => ({ ...signs(id), dark: id === "b" });
  expect(oneOf(["a", "b"], broken)).toMatchObject({ shown: { dark: true }, differ: true });
});
