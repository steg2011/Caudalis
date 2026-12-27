import { expect, test } from "vitest";
import { type Cell, type Order, next, sorted } from "./sort";

const names = (cells: Cell[], order: Order | undefined) => sorted(cells.map((cell) => ({ by: [cell] })), order).map((row) => row.by[0]);

test("numbers within names count as numbers", () => {
  expect(names(["VSS10", "VSS9", "LUM1"], { column: 0, down: false })).toEqual(["LUM1", "VSS9", "VSS10"]);
  expect(names([10, 9, 100], { column: 0, down: true })).toEqual([100, 10, 9]);
});

test("nothing goes to the end, whichever way round", () => {
  expect(names([undefined, "b", "", "a"], { column: 0, down: false })).toEqual(["a", "b", undefined, ""]);
  expect(names([undefined, "b", "", "a"], { column: 0, down: true })).toEqual(["b", "a", undefined, ""]);
});

test("a heading sorts up, then down, and then no more", () => {
  const up = next(undefined, 2);
  expect(up).toEqual({ column: 2, down: false });
  expect(next(up, 2)).toEqual({ column: 2, down: true });
  expect(next(next(up, 2), 2)).toBeUndefined();
  expect(next(up, 1)).toEqual({ column: 1, down: false });
});
