// What signs look like.

import type { Gantry, LaneState, OutputValue } from "./api";

/** What there is to know about each sign. */
export interface Shown {
  value?: OutputValue;
  /** It does not work, or nothing is heard of it. */
  dark: boolean;
  /** `proposed` if it would show this, `plan` if a plan makes it show this. */
  by?: "proposed" | "plan";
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

function said(value: OutputValue | undefined): string {
  if (value?.speedKmh !== undefined) return `${value.speedKmh} km/h`;
  if (value?.lane) return value.lane.replace("LANE_STATE_", "").replace("_", " ").toLowerCase();
  return value?.text || "blank";
}

export function Face({ id, kind, shown }: { id: string; kind: "speed" | "lane" | "message"; shown: Shown }) {
  const { value, dark, by } = shown;
  const says = dark ? "does not work" : said(value);
  return (
    <span className={`face ${kind} ${by ?? ""} ${dark ? "dark" : ""}`} title={`${id}: ${says}`}>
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
      {gantry.speed && <Face id={gantry.speed} kind="speed" shown={signs(gantry.speed)} />}
      {gantry.message && <Face id={gantry.message} kind="message" shown={signs(gantry.message)} />}
    </span>
  );
}
