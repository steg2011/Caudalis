// What signs look like.

import type { Gantry, LaneState, OutputValue } from "./api";
import type { Kind } from "./signs";
import { said } from "./words";

/** What there is to know about each sign. */
export interface Shown {
  value?: OutputValue | null;
  /** It does not work, or nothing is heard of it. */
  dark: boolean;
  /** `proposed` if it would show this, `plan` if a plan makes it show this, `hand` if a person does. */
  by?: "proposed" | "plan" | "hand";
  /** It belongs to the plan that somebody looks at, or is about to end. */
  marked?: "chosen" | "ending";
}

export type Signs = (id: string) => Shown;

function Lane({ state }: { state?: LaneState }) {
  const draw = {
    LANE_STATE_CLOSED: ["closed", "M6 6 18 18M18 6 6 18"],
    LANE_STATE_OPEN: ["open", "M12 4V19M6 13l6 6 6-6"],
    LANE_STATE_MERGE_LEFT: ["merge", "M18 5 6 18M6 9V18H15"],
    LANE_STATE_MERGE_RIGHT: ["merge", "M6 5 18 18M18 9V18H9"],
    LANE_STATE_UNSPECIFIED: ["", ""],
  }[state ?? "LANE_STATE_UNSPECIFIED"];
  return (
    <svg viewBox="0 0 24 24" className={draw[0]} aria-hidden="true">
      <path d={draw[1]} />
    </svg>
  );
}

export function Face({ id, kind, shown }: { id: string; kind: Kind; shown: Shown }) {
  const { value, dark, by, marked } = shown;
  const says = dark ? "does not work" : said(value);
  return (
    <span className={`face ${kind} ${by ?? ""} ${dark ? "dark" : ""} ${marked ?? ""}`} title={`${id}: ${says}`}>
      {dark ? (
        "?"
      ) : kind === "lane" ? (
        value?.speedKmh !== undefined ? (
          <span className="kmh">{value.speedKmh}</span>
        ) : (
          <Lane state={value?.lane} />
        )
      ) : kind === "speed" ? (
        value?.speedKmh
      ) : (
        value?.text
      )}
    </span>
  );
}

/** All signs over the road at one place, lane 1 on the left. */
export function GantryFace({ gantry, signs }: { gantry: Gantry; signs: Signs }) {
  const lanes = [...gantry.lanes].sort((a, b) => a.lane - b.lane);
  return (
    <span className="gantry">
      {lanes.length > 0 && (
        <span className="lanes">
          {lanes.map(({ deviceId }) => (
            <Face key={deviceId} id={deviceId} kind="lane" shown={signs(deviceId)} />
          ))}
        </span>
      )}
      {gantry.speeds.length > 0 && (
        <span className="pair">
          {gantry.speeds.map(({ deviceId }) => (
            <Face key={deviceId} id={deviceId} kind="speed" shown={signs(deviceId)} />
          ))}
        </span>
      )}
      {gantry.message && <Face id={gantry.message} kind="message" shown={signs(gantry.message)} />}
    </span>
  );
}
