import { Hand } from "./faces";

/** The one mark of what an operator has set by hand, in words (spec 046, A9). */
export function HeldChip({ count }: { count?: number }) {
  return (
    <span className="chip held-chip">
      <Hand /> {count === undefined ? "Operator" : `${count} set by an operator`}
    </span>
  );
}
