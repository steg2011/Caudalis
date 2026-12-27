// What is wrong now, and what nobody has acknowledged (spec 044).

import type { Place, StandingAlarm } from "./api";
import { sightOf } from "./detectors";
import type { Sign } from "./signs";
import { distance } from "./words";

export const PRIORITIES = ["CRITICAL", "HIGH", "MEDIUM", "LOW"] as const;
export type Priority = (typeof PRIORITIES)[number];

export const PRIORITY_NAMES: Record<Priority, string> = { CRITICAL: "Critical", HIGH: "High", MEDIUM: "Medium", LOW: "Low" };

export const priorityOf = (alarm: StandingAlarm): Priority =>
  PRIORITIES.find((priority) => alarm.priority === `PRIORITY_${priority}`) ?? "LOW";

const KINDS: Record<string, string> = {
  no_control: "Nobody in control",
  node_silent: "Server not heard",
  field_silent: "Field processor not heard",
  no_holder: "Signs without a field processor",
  plan_incomplete: "Plan not on every sign",
  plan_left: "Ended plan still shown",
  sign_dark: "Sign dark",
  sign_silent: "Sign not heard",
  sign_refuses: "Sign refuses",
  sign_unknown: "Sign blank",
  sign_in_hand: "Sign in use at its cabinet",
  signs_moved: "Signs moved",
  not_acknowledged: "Sign did not confirm",
  road_refused: "Road version not loaded",
  camera_sees: "Seen by a camera",
  congestion: "Congestion",
  cameras_silent: "Cameras not heard",
  camera_off: "Camera without a picture",
  loops_silent: "Road loops measure nothing",
};

/** What a kind of alarm is called. */
export function called(kind: string): string {
  const words = kind.replaceAll("_", " ");
  return KINDS[kind] ?? words.charAt(0).toUpperCase() + words.slice(1);
}

/** What an alarm is called. That of a camera is named after what it sees. */
export const titled = ({ kind, key }: StandingAlarm): string => (kind === "camera_sees" && sightOf(key)) || called(kind);

const ADVICE: Record<string, string> = {
  no_control: "Warn drivers in another way. Look at the page Servers, and call whoever looks after them.",
  node_silent: "The other servers carry on. Somebody has to look at this one.",
  field_silent: "Look at its signs by camera if you can. Change the plans that need them. Then somebody has to look at the cabinet.",
  no_holder: "Bring a field processor back. Until then warn drivers in another way if the signs are wrong.",
  plan_incomplete: "Look at the plan on the map. If it makes no sense without those signs, change it: it is then worked out around them.",
  plan_left: "It is told again as soon as the sign is heard. If it stays, somebody has to look at the sign.",
  sign_dark: "Plans are worked out around it. Somebody has to repair it.",
  sign_silent: "Compare the configuration of the field processor with the road.",
  sign_refuses: "Do not count on this sign. If the reason is not about traffic, somebody has to look at the controller.",
  sign_unknown: "It is told what to show as soon as the platform can be sure. If it stays for more than a minute, set it by hand.",
  sign_in_hand: "If you do not know of any work there, ask who it is.",
  signs_moved: "Nothing for these signs. Find out what is wrong with the field processor that they belong to.",
  camera_sees: "Look at the picture of the camera. If it is true, make an incident of it: its place, lanes and kind are filled in, and you confirm the plan.",
  congestion: "Look for the cause further on. Make an incident of it if drivers have to be warned.",
  cameras_silent: "Nobody is told of incidents at these cameras. Somebody has to look at the integration and at the camera server.",
  camera_off: "Somebody has to look at the camera, or at the network to it if there are many.",
  loops_silent: "Nobody is told of congestion there. Somebody has to look at the unit of the loops and at its driver.",
  rejected: "Do not count on this sign. Change the plan if it makes no sense without it.",
  skipped_sign_returned: "Change the plan, so that it uses the sign again.",
};

/** The page that shows more of it, if the map does not. */
export const pageOf = (kind: string): [string, string] | undefined =>
  kind === "field_silent" || kind === "signs_moved"
    ? ["#/cabinets", "Field processors"]
    : kind === "node_silent" || kind === "no_control"
      ? ["#/servers", "Servers"]
      : ["cameras_silent", "camera_off", "loops_silent"].includes(kind)
        ? ["#/detectors", "Detectors"]
        : undefined;

export const advice = (kind: string): string => ADVICE[kind] ?? "The runbook “Alarms” says what to do.";

export const stands = (alarm: StandingAlarm): boolean => alarm.endedMs === "0";
/** Such as a refused order: there is no telling when it is over. */
export const onlyHappened = (alarm: StandingAlarm): boolean => alarm.endedMs === alarm.sinceMs;
export const isNew = (alarm: StandingAlarm): boolean => !alarm.acknowledged;

/** The most urgent first, of those what nobody has seen, and then the newest. */
export const inOrder = (alarms: StandingAlarm[]): StandingAlarm[] =>
  [...alarms].sort(
    (a, b) =>
      PRIORITIES.indexOf(priorityOf(a)) - PRIORITIES.indexOf(priorityOf(b)) ||
      Number(isNew(b)) - Number(isNew(a)) ||
      Number(b.sinceMs) - Number(a.sinceMs),
  );

/** The places on the road that an alarm is about, those of its signs if it does not say. */
export function placesOf(alarm: StandingAlarm, signs: Map<string, Sign>): Place[] {
  if (alarm.place) return [alarm.place];
  const found = alarm.deviceIds.flatMap((id) => signs.get(id) ?? []);
  return found.map(({ corridor, positionM }) => ({ corridor: corridor.id, positionM, lanes: [] }));
}

/** Where that is, in words. */
export function where(places: Place[], names: (corridor: string) => string): string {
  const [first] = places;
  if (!first) return "";
  const corridors = new Set(places.map((place) => place.corridor));
  if (corridors.size > 2) return `${names(first.corridor)} and ${corridors.size - 1} other roads`;
  const parts = [...corridors].map((corridor) => {
    const at = places.filter((place) => place.corridor === corridor).map((place) => place.positionM);
    const [least, most] = [Math.min(...at), Math.max(...at)];
    const lanes = places.length === 1 && first.lanes.length > 0 ? `, lane ${first.lanes.join(" and ")}` : "";
    return `${names(corridor)}, ${distance(least)}${most > least ? ` to ${distance(most)}` : ""}${lanes}`;
  });
  return parts.join("; ");
}
