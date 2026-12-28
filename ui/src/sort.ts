// Tables sorted by any column (spec 046, A6).

/** What a cell counts as when its column is sorted. Nothing goes to the end, whichever way round. */
export type Cell = string | number | boolean | undefined;

export interface Order {
  column: number;
  down: boolean;
}

const words = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

const missing = (cell: Cell) => cell === undefined || cell === "" || Number.isNaN(cell);

/** VSS9 is before VSS10. */
export function compare(a: Cell, b: Cell): number {
  if (typeof a === "string" || typeof b === "string") return words.compare(String(a), String(b));
  return Number(a) - Number(b);
}

/** Rows that are alike in this column stay in the order in which they were. */
export function sorted<T extends { by: Cell[] }>(rows: T[], order: Order | undefined): T[] {
  if (!order) return rows;
  const { column, down } = order;
  return [...rows].sort((a, b) => {
    const [x, y] = [a.by[column], b.by[column]];
    if (missing(x) || missing(y)) return Number(missing(x)) - Number(missing(y));
    return down ? compare(y, x) : compare(x, y);
  });
}

/** Up, then down, and then as the page had it. */
export function next(order: Order | undefined, column: number): Order | undefined {
  if (order?.column !== column) return { column, down: false };
  return order.down ? undefined : { column, down: true };
}
