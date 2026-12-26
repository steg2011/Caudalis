import { useState } from "react";
import type { LaneState, OutputValue } from "./api";
import { type Sign, same } from "./signs";

const SPEEDS = [40, 60, 80, 90, 100, 110];
const LANES: [LaneState, string][] = [
  ["LANE_STATE_CLOSED", "Closed ✕"],
  ["LANE_STATE_MERGE_LEFT", "← Merge left"],
  ["LANE_STATE_MERGE_RIGHT", "Merge right →"],
];

interface Props {
  sign: Pick<Sign, "kind">;
  value?: OutputValue;
  pick: (value: OutputValue) => void;
}

/** Everything that a sign of this kind can show. */
export function ValuePicker({ sign, value, pick }: Props) {
  const [text, setText] = useState(value?.text ?? "");
  if (sign.kind === "message") {
    return (
      <form
        className="picker"
        onSubmit={(event) => {
          event.preventDefault();
          pick({ text: text.trim().toUpperCase() });
        }}
      >
        <textarea
          rows={2}
          maxLength={90}
          aria-label="Message"
          placeholder="COLLISION AHEAD"
          value={text}
          onChange={(event) => setText(event.target.value)}
        />
        <button type="submit" disabled={text.trim() === ""}>
          Use this text
        </button>
      </form>
    );
  }
  const choice = (option: OutputValue, name: string) => (
    <button key={name} type="button" aria-pressed={same(option, value)} onClick={() => pick(option)}>
      {name}
    </button>
  );
  return (
    <div className="picker">
      {SPEEDS.map((speedKmh) => choice({ speedKmh }, String(speedKmh)))}
      {sign.kind === "lane" && LANES.map(([lane, name]) => choice({ lane }, name))}
    </div>
  );
}
