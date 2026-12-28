import { Fragment, type ReactNode, useState } from "react";
import { type Cell, type Order, next, sorted } from "./sort";

export interface Row {
  key: string;
  /** What each column is sorted by. A column of which no row has anything cannot be sorted. */
  by: Cell[];
  /** One row of the table, or several that stay together. */
  row: ReactNode;
}

/** A click on a heading sorts by it, and another one the other way round. */
export function Table({ heads, rows, none, tall }: { heads: string[]; rows: Row[]; none: string; tall?: boolean }) {
  const [order, setOrder] = useState<Order>();
  const heading = (head: string, column: number) => {
    const by = order?.column === column ? order : undefined;
    const turn = by ? (by.down ? "descending" : "ascending") : undefined;
    if (head === "" || (rows.length > 0 && rows.every((row) => row.by[column] === undefined))) {
      return <th key={column} className={column === heads.length - 1 ? "end" : undefined}>{head}</th>;
    }
    return (
      <th key={column} aria-sort={turn}>
        <button type="button" title={`Sort by ${head.toLowerCase()}`} onClick={() => setOrder(next(order, column))}>
          {head} <i aria-hidden="true">{by ? (by.down ? "▼" : "▲") : "↕"}</i>
        </button>
      </th>
    );
  };
  return (
    <div className={tall ? "scroll tall" : "scroll"}>
      <table>
        <thead>
          <tr>{heads.map(heading)}</tr>
        </thead>
        <tbody>
          {sorted(rows, order).map(({ key, row }) => (
            <Fragment key={key}>{row}</Fragment>
          ))}
          {rows.length === 0 && (
            <tr>
              <td colSpan={heads.length} className="empty">
                {none}
              </td>
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}
