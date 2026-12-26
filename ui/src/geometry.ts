// Places on the road: from running distance to the map and back (spec 028, A4).

export type LngLat = [number, number];

/** The line of a corridor, with the running distance of each of its points. */
export interface Line {
  corridor: string;
  /** With the road, so that it stands alone. */
  name: string;
  /** Which way it goes, beside the name of the road. */
  way: string;
  points: LngLat[];
  positions: number[];
  /** The road that it is a part of, such as the M1. */
  road: string;
  /** Its parts between interchanges, in the direction of travel. A ramp has none. */
  segments: Segment[];
  /** Where traffic can leave it, in the direction of travel (spec 037, A13). */
  exits: Exit[];
  /** Where a ramp leaves another corridor. */
  leaves?: { corridor: string; atM: number };
}

export interface Exit {
  name: string;
  atM: number;
}

export interface Segment {
  name: string;
  fromM: number;
}

export interface MapFile {
  features: {
    geometry: { coordinates: LngLat[] };
    properties: {
      corridor: string;
      name: string;
      way?: string;
      road: string;
      leaves?: { corridor: string; at_m: number };
      position_m: number[];
      segments?: { from_m: number; name: string }[];
      exits?: { at_m: number; name: string }[];
    };
  }[];
}

export function lines(file: MapFile): Map<string, Line> {
  return new Map(
    file.features.map(({ geometry, properties }) => [
      properties.corridor,
      {
        corridor: properties.corridor,
        name: properties.name,
        way: properties.way ?? properties.name,
        leaves: properties.leaves && { corridor: properties.leaves.corridor, atM: properties.leaves.at_m },
        points: geometry.coordinates,
        positions: properties.position_m,
        road: properties.road,
        exits: (properties.exits ?? []).map(({ at_m, name }) => ({ atM: at_m, name })),
        segments: (properties.segments ?? []).map(({ from_m, name }) => ({ fromM: from_m, name })),
      },
    ]),
  );
}

/** Places along a part of a corridor, enough of them to see a bend. */
export const along = (corridor: string, fromM: number, toM: number) =>
  Array.from({ length: 11 }, (_, i) => ({ corridor, positionM: Math.round(fromM + ((toM - fromM) * i) / 10) }));

export interface Goal {
  road: string;
  name: string;
  places: { corridor: string; positionM: number }[];
}

/** Every road and every segment of it, to go to. A segment that both carriageways have is there once. */
export function goals(lines: Iterable<Line>): Goal[] {
  const roads = new Map<string, Line[]>();
  for (const line of lines) {
    if (line.segments.length > 0) roads.set(line.road, [...(roads.get(line.road) ?? []), line]);
  }
  return [...roads].flatMap(([road, ways]) => {
    const end = (line: Line) => line.positions.at(-1) ?? 0;
    const [first] = ways;
    const parts = first!.segments.map(({ name, fromM }, i) => {
      const toM = first!.segments[i + 1]?.fromM ?? end(first!);
      return { road, name, places: along(first!.corridor, fromM, toM) };
    });
    const whole = { road, name: road, places: ways.flatMap((line) => along(line.corridor, 0, end(line))) };
    return parts.length > 1 ? [whole, ...parts] : [whole];
  });
}

/** How far apart speed signs may be for a page to offer them as one group. */
export const METRES_NEAR = 1_000;

/** The exit that traffic comes to next. */
export const exitAfter = (line: Line | undefined, positionM: number): Exit | undefined =>
  line?.exits.find((exit) => exit.atM > positionM);

const METRES_PER_DEGREE = 111_320;

/** Metres east and north of a point. Flat, which is near enough for a few kilometres. */
function metres(from: LngLat, to: LngLat): [number, number] {
  const shrink = Math.cos((from[1] * Math.PI) / 180);
  return [(to[0] - from[0]) * METRES_PER_DEGREE * shrink, (to[1] - from[1]) * METRES_PER_DEGREE];
}

/** Where a corridor is nearest to a point: the running distance there, how far away it is, and how far to
 * the right of the line in the direction of travel, or less than zero for the left. */
export function nearest(line: Line, to: LngLat): { positionM: number; awayM: number; rightM: number } {
  let best = { positionM: line.positions[0] ?? 0, awayM: Infinity, rightM: 0 };
  for (let i = 1; i < line.points.length; i++) {
    const a = metres(to, line.points[i - 1]!);
    const b = metres(to, line.points[i]!);
    const along = [b[0] - a[0], b[1] - a[1]] as const;
    const length = along[0] ** 2 + along[1] ** 2;
    const part = length === 0 ? 0 : -(a[0] * along[0] + a[1] * along[1]) / length;
    const t = Math.min(1, Math.max(0, part));
    const awayM = Math.hypot(a[0] + t * along[0], a[1] + t * along[1]);
    if (awayM < best.awayM) {
      const from = line.positions[i - 1]!;
      const right = a[0] * along[1] - a[1] * along[0] > 0 ? -1 : 1;
      best = { positionM: Math.round(from + t * (line.positions[i]! - from)), awayM, rightM: right * awayM };
    }
  }
  return best;
}

/** The point at a running distance, and the direction of travel in degrees clockwise from north. */
export function at(line: Line, positionM: number): { point: LngLat; heading: number } {
  const last = line.positions.length - 1;
  let i = line.positions.findIndex((position, i) => i > 0 && position >= positionM);
  if (i < 0) i = last;
  // Two points in the same place have no direction.
  let from = i - 1;
  while (from > 0 && line.positions[from] === line.positions[i]) from--;
  const [start, end] = [line.positions[from]!, line.positions[i]!];
  const [a, b] = [line.points[from]!, line.points[i]!];
  const t = end === start ? 0 : Math.min(1, Math.max(0, (positionM - start) / (end - start)));
  const [east, north] = metres(a, b);
  return {
    point: [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])],
    heading: ((Math.atan2(east, north) * 180) / Math.PI + 360) % 360,
  };
}

/** The part of a line between two running distances. */
export function between(line: Line, fromM: number, toM: number): LngLat[] {
  const inside = line.points.filter((_, i) => line.positions[i]! > fromM && line.positions[i]! < toM);
  return [at(line, fromM).point, ...inside, at(line, toM).point];
}

export const LANE_M = 3.5;

/** The lane so far to the right of the middle of the road, or none if that is beside the road. Lane 1 is
 * the leftmost. */
export function laneAt(rightM: number, lanes: number): number | undefined {
  const lane = Math.floor(rightM / LANE_M + lanes / 2) + 1;
  // Half a lane beside the road is near enough.
  const near = Math.abs(rightM) <= ((lanes + 1) * LANE_M) / 2;
  return near ? Math.min(lanes, Math.max(1, lane)) : undefined;
}

/** How many lanes to the right of the middle of the road the middle of a lane is. */
export const laneOffset = (lane: number, lanes: number) => lane - (lanes + 1) / 2;

/** How wide a lane is on the map, in pixels. */
export const lanePixels = (zoom: number, latitude: number) =>
  (LANE_M * 2 ** zoom) / (78_271.517 * Math.cos((latitude * Math.PI) / 180));
