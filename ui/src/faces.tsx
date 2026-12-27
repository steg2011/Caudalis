// What signs look like.

import type { Gantry, LaneState, OutputValue } from "./api";
import { type Kind, same } from "./signs";
import { said } from "./words";

/** What there is to know about each sign. */
export interface Shown {
  value?: OutputValue | null;
  /** It does not work, or nothing is heard of it. */
  dark: boolean;
  /** `proposed` if it would show this, `plan` if a plan makes it show this, `hand` if an operator does, `cabinet` if somebody at
   * the roadside does. */
  by?: "proposed" | "plan" | "hand" | "cabinet";
  /** An operator has set it by hand. A plan cannot change that. */
  held?: boolean;
  /** It belongs to the plan that somebody looks at, or is about to end. */
  marked?: "chosen" | "ending";
}

export type Signs = (id: string) => Shown;

/** The one mark of whatever an operator has set by hand (spec 046, A9). */
export function Hand() {
  return (
    <svg viewBox="0 0 24 24" className="hand-mark" aria-hidden="true">
      <path d="M8.5 13V5.8a1.4 1.4 0 0 1 2.8 0V11M11.3 11V4.4a1.4 1.4 0 0 1 2.8 0V11M14.1 11V5.8a1.4 1.4 0 0 1 2.8 0V15c0 3.8-2.2 6-5.4 6-2.6 0-4-1.2-5.2-3.3L4 13.6c-.8-1.500.9-2.700 2.100-1.500L8.500 14.500" />
    </svg>
  );
}

/** Signs that act together, as the one that they are to a driver: the most urgent, and whether the others differ (A7). */
export function oneOf(ids: string[], signs: Signs): { id: string; shown: Shown; differ: boolean } {
  const all = ids.map(signs);
  const urgent = (shown: Shown) => [shown.dark, shown.held, shown.by !== undefined].findIndex(Boolean) >>> 0;
  const shown = [...all].sort((a, b) => urgent(a) - urgent(b))[0]!;
  const differ = all.some((one) => one.dark !== shown.dark || Boolean(one.held) !== Boolean(shown.held) || !same(one.value, shown.value));
  return { id: ids.join(" + "), shown, differ };
}

/** The face of signs that act together, marked if they differ. */
export function Together({ ids, signs }: { ids: string[]; signs: Signs }) {
  const { id, shown, differ } = oneOf(ids, signs);
  return (
    <span className="together">
      <Face id={id} kind="speed" shown={shown} />
      {differ && (
        <b className="differ" title="These signs act together, and show different things">
          ≠
        </b>
      )}
    </span>
  );
}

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
        <Together ids={gantry.speeds.map((sign) => sign.deviceId)} signs={signs} />
      )}
      {gantry.message && <Face id={gantry.message} kind="message" shown={signs(gantry.message)} />}
    </span>
  );
}
