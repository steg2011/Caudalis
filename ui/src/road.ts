// The road as the pages use it: with the lanes of each place, and with speed signs that act together as one place.

import type { Corridor, Gantry, Layout, Road, RoadAnswer } from "./api";

/** Puts together what two routes say (spec 036, A9). */
export function roadOf(road: RoadAnswer, layout: Layout): Road {
  const layouts = new Map(layout.corridors.map((corridor) => [corridor.id, corridor]));
  const corridors = road.corridors.map((corridor): Corridor => {
    const groups = new Map(layouts.get(corridor.id)?.groups.map((group) => [group.signs[0]?.deviceId, group]));
    const gantries = corridor.gantries.flatMap(({ speed, ...gantry }): Gantry[] => {
      if (speed === "") return [{ ...gantry, speeds: [], byHand: false }];
      const group = groups.get(speed);
      // The route has an entry for each sign. The first one stands for the group.
      return group ? [{ ...gantry, speeds: group.signs, byHand: group.byHand }] : [];
    });
    return { ...corridor, gantries, laneChanges: layouts.get(corridor.id)?.laneChanges ?? [] };
  });
  return { version: road.version, canChangeGroups: layout.canChangeGroups, corridors };
}

/** How many lanes there are at a place. */
export const lanesAt = ({ lanes, laneChanges }: Corridor, positionM: number): number =>
  laneChanges.reduce((count, change) => (change.positionM <= positionM ? change.lanes : count), lanes);

/** The number that a lane has at another place. One that is not there leads into the lane beside it. */
export function laneAlong(corridor: Corridor, lane: number, fromM: number, toM: number): number {
  const [first, last] = [Math.min(fromM, toM), Math.max(fromM, toM)];
  const passed = corridor.laneChanges.filter((change) => change.positionM > first && change.positionM <= last);
  const steps = passed.map((change) => {
    const counts = [lanesAt(corridor, change.positionM - 1), change.lanes] as const;
    return { onLeft: change.onLeft, had: counts[fromM <= toM ? 0 : 1], has: counts[fromM <= toM ? 1 : 0] };
  });
  if (fromM > toM) steps.reverse();
  return steps.reduce((l, { onLeft, had, has }) => Math.min(has, Math.max(1, onLeft ? l + has - had : l)), lane);
}

export interface Stretch {
  fromM: number;
  toM: number;
  lanes: number;
}

/** The parts of a stretch of road that each have one number of lanes. */
export function stretches(corridor: Corridor, fromM: number, toM: number): Stretch[] {
  const inside = corridor.laneChanges.map((change) => change.positionM).filter((at) => at > fromM && at < toM);
  const ends = [fromM, ...inside, toM];
  return ends.slice(1).map((end, i) => ({ fromM: ends[i]!, toM: end, lanes: lanesAt(corridor, ends[i]!) }));
}
