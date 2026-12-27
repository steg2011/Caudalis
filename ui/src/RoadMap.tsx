// The map: the road, its signs, and the place of the incident.

import { useEffect, useMemo, useRef, useState } from "react";
import { type ExpressionSpecification, type GeoJSONSource, LngLatBounds, Map as MapLibre, NavigationControl, ScaleControl, setWorkerUrl } from "maplibre-gl";
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url";
import "maplibre-gl/dist/maplibre-gl.css";
import type { Corridor, Detectors, Gantry, IncidentKind, Road } from "./api";
import { CAMERA_STATES, LOOPS_STATES, cameraState, loopsState } from "./detectors";
import { GantryFace, Hand, type Signs } from "./faces";
import { type Line, type LngLat, at, between, laneAt, laneOffset, lanePixels, nearest } from "./geometry";
import { type Layers, shownOf } from "./layers";
import { lanesAt, stretches } from "./road";
import { distance, kindName, signsOf } from "./words";

setWorkerUrl(workerUrl);

export interface Place {
  corridor: string;
  positionM: number;
}

/** From here on every gantry is drawn. Further out, only those that a plan or a proposal uses. */
const ALL_FROM = 13.5;
const USED_FROM = 10.5;
/** From here on every camera and loop is drawn. Further out, only those that report something. */
const DETECTORS_FROM = 12;
/** From here on there are lanes to see and to click on. */
export const LANES_FROM = 17.5;
/** How long a closed lane is drawn, to each side of the incident. */
const CLOSED_M = 40;

interface Props {
  road: Road;
  map: Map<string, Line>;
  signs: Signs;
  detectors: Detectors;
  detector?: string;
  onDetector: (id: string) => void;
  /** Where something has happened. */
  incidents: (Place & { incidentId: string; kind: IncidentKind; blockedLanes: number[] })[];
  /** The one that somebody looks at. */
  chosen?: string;
  draft?: Place & { blockedLanes: number[] };
  /** Where the draft sends traffic off, with the names of the exits. */
  exits: (Place & { name: string })[];
  /** The signs of the proposal, to bring into view. */
  focus?: { key: string; places: Place[] };
  selected?: string;
  streets: boolean;
  /** What to show of all there is. */
  layers: Layers;
  /** Another number brings the whole plan into view. */
  whole: number;
  /** `nearM` is how far a click may be from the road at this zoom. There is a lane if it was one that was
   * clicked on. */
  onPick: (point: LngLat, nearM: number, on?: Place & { lane: number }) => void;
  onSelect: (gantry: string) => void;
  onIncident: (incident: string) => void;
}

interface Part {
  coordinates: LngLat[];
  /** How many lanes to the right of the middle. */
  offset?: number;
}

const collection = (parts: Part[]) => ({
  type: "FeatureCollection" as const,
  features: parts.map(({ coordinates, offset = 0 }) => ({
    type: "Feature" as const,
    properties: { offset },
    geometry: { type: "LineString" as const, coordinates },
  })),
});

type Box = { x: number; y: number; wide: number; high: number };

/** About how much room the signs of a place take on the map, in pixels. */
function boxOf({ speeds, message, lanes }: Gantry, [x, y]: readonly [number, number]): Box {
  const wide = Math.max(lanes.length * 23 + 4, speeds.length > 0 ? 40 : 0, message ? 80 : 0);
  return { x, y, wide, high: (lanes.length > 0 ? 26 : 0) + (speeds.length > 0 ? 40 : 0) + (message ? 30 : 0) };
}

const overlap = (a: Box, b: Box) =>
  Math.abs(a.x - b.x) < (a.wide + b.wide) / 2 && Math.abs(a.y - b.y) < (a.high + b.high) / 2;

/** An administrator can keep signs apart that stand near each other, so a sign has to tell places apart. */
export const gantryKey = (corridor: string, gantry: Gantry) => `${corridor}@${gantry.positionM}@${signsOf(gantry)[0] ?? ""}`;

export function RoadMap(props: Props) {
  const { road, map: linesOf, signs, incidents, draft, focus, selected, streets, whole, layers } = props;
  const box = useRef<HTMLDivElement>(null);
  const [map, setMap] = useState<MapLibre>();
  // Grows with each frame in which the map moved, so that the signs move with it.
  const [, moved] = useState(0);
  const pick = useRef(props.onPick);
  pick.current = props.onPick;
  const [hover, setHover] = useState<{ x: number; y: number; text: string }>();
  // The map is drawn anew only for other lanes, and not for another group of signs.
  const layout = JSON.stringify(road.corridors.map(({ id, lanes, laneChanges }) => ({ id, lanes, laneChanges })));
  const lanesOf = useMemo(() => {
    const known = new Map((JSON.parse(layout) as Corridor[]).map((c) => [c.id, c]));
    return (corridor: string, positionM: number) => {
      const found = known.get(corridor);
      return found ? lanesAt(found, positionM) : 1;
    };
  }, [layout]);

  useEffect(() => {
    const all = [...linesOf.values()];
    const bounds = new LngLatBounds();
    // The end near Adelaide has nearly all of the signs.
    for (const line of all) {
      line.points.forEach((point) => point[0] < 138.76 && bounds.extend(point));
    }
    const lanes = all.flatMap((line) => {
      const corridor = (JSON.parse(layout) as Corridor[]).find((c) => c.id === line.corridor);
      const end = line.positions.at(-1) ?? 0;
      const parts = corridor ? stretches(corridor, line.positions[0] ?? 0, end) : [];
      return parts.flatMap(({ fromM, toM, lanes: count }) => {
        const coordinates = between(line, fromM, toM);
        return Array.from({ length: count }, (_, i) => ({ coordinates, offset: laneOffset(i + 1, count) }));
      });
    });
    const middle = all[0]?.points[0]?.[1] ?? 0;
    const wide = (zoom: number) => lanePixels(zoom, middle);
    // A lane is as wide as on the ground, so it doubles with each step of the zoom.
    const width = (part: number) =>
      ["interpolate", ["exponential", 2], ["zoom"], 15, part * wide(15), 21, part * wide(21)] as ExpressionSpecification;
    const offset = [
      "interpolate",
      ["exponential", 2],
      ["zoom"],
      15,
      ["*", ["get", "offset"], wide(15)],
      21,
      ["*", ["get", "offset"], wide(21)],
    ] as ExpressionSpecification;
    const map = new MapLibre({
      container: box.current!,
      bounds,
      fitBoundsOptions: { padding: 50 },
      dragRotate: false,
      pitchWithRotate: false,
      maxZoom: 20.5,
      attributionControl: { compact: false },
      style: {
        version: 8,
        sources: {
          streets: {
            type: "raster",
            tiles: ["https://tile.openstreetmap.org/{z}/{x}/{y}.png"],
            tileSize: 256,
            maxzoom: 19,
            attribution: "© OpenStreetMap contributors",
          },
          road: {
            type: "geojson",
            data: collection(all.map((line) => ({ coordinates: line.points }))),
            attribution: "Road: Government of South Australia, CC BY",
          },
          slowed: { type: "geojson", data: collection([]) },
          lanes: { type: "geojson", data: collection(lanes) },
          closed: { type: "geojson", data: collection([]) },
        },
        layers: [
          { id: "ground", type: "background", paint: { "background-color": "#eef1f4" } },
          {
            id: "streets",
            type: "raster",
            source: "streets",
            paint: { "raster-saturation": -0.75, "raster-opacity": 0.65 },
          },
          {
            id: "edge",
            type: "line",
            source: "road",
            layout: { "line-cap": "round", "line-join": "round" },
            maxzoom: LANES_FROM,
            paint: { "line-color": "#ffffff", "line-width": ["interpolate", ["linear"], ["zoom"], 9, 4, 16, 14] },
          },
          {
            id: "road",
            type: "line",
            source: "road",
            layout: { "line-cap": "round", "line-join": "round" },
            maxzoom: LANES_FROM,
            paint: { "line-color": "#5c6670", "line-width": ["interpolate", ["linear"], ["zoom"], 9, 2, 16, 9] },
          },
          {
            id: "slowed",
            type: "line",
            source: "slowed",
            layout: { "line-cap": "round", "line-join": "round" },
            maxzoom: LANES_FROM,
            paint: { "line-color": "#fcaf17", "line-width": ["interpolate", ["linear"], ["zoom"], 9, 3, 16, 9] },
          },
          {
            id: "lanes",
            type: "line",
            source: "lanes",
            minzoom: LANES_FROM,
            layout: { "line-join": "round" },
            paint: { "line-color": "#5c6670", "line-width": width(0.92), "line-offset": offset },
          },
          {
            id: "closed",
            type: "line",
            source: "closed",
            minzoom: LANES_FROM,
            layout: { "line-join": "round" },
            paint: { "line-color": "#ed174c", "line-width": width(0.92), "line-offset": offset },
          },
        ],
      },
    });
    map.touchZoomRotate.disableRotation();
    map.addControl(new NavigationControl({ showCompass: false }), "top-right");
    map.addControl(new ScaleControl(), "bottom-left");
    /** The lane under the pointer, once the map is near enough to tell. */
    const laneUnder = (to: LngLat) => {
      if (map.getZoom() < LANES_FROM) return undefined;
      const found = all.map((line) => ({ line, ...nearest(line, to) })).sort((a, b) => a.awayM - b.awayM)[0];
      const lane = found && laneAt(found.rightM, lanesOf(found.line.corridor, found.positionM));
      return lane ? { corridor: found.line.corridor, name: found.line.name, positionM: found.positionM, lane } : undefined;
    };
    map.on("click", ({ point, lngLat }) => {
      const near = map.unproject([point.x + 25, point.y]).distanceTo(lngLat);
      const to: LngLat = [lngLat.lng, lngLat.lat];
      pick.current(to, Math.max(near, map.getZoom() < LANES_FROM ? 100 : 25), laneUnder(to));
    });
    map.on("mousemove", ({ point, lngLat }) => {
      const on = laneUnder([lngLat.lng, lngLat.lat]);
      setHover(on && { x: point.x, y: point.y, text: `Lane ${on.lane}, ${distance(on.positionM)}, ${on.name}` });
    });
    map.on("mouseout", () => setHover(undefined));
    map.on("movestart", () => setHover(undefined));
    const frame = () => moved((n) => n + 1);
    map.on("move", frame);
    map.on("resize", frame);
    map.on("load", () => setMap(map));
    return () => {
      setMap(undefined);
      map.remove();
    };
  }, [linesOf, layout, lanesOf]);

  useEffect(() => {
    map?.setLayoutProperty("streets", "visibility", streets ? "visible" : "none");
  }, [map, streets]);

  // The road between the first sign of the proposal and the incident.
  useEffect(() => {
    if (!map) return;
    const parts: Part[] = [];
    const first = new Map<string, number>();
    for (const { corridor, positionM } of focus?.places ?? []) {
      first.set(corridor, Math.min(positionM, first.get(corridor) ?? Infinity));
    }
    for (const [corridor, from] of first) {
      const line = linesOf.get(corridor);
      const joins = road.corridors.find((c) => c.id === corridor)?.joins;
      const end = corridor === draft?.corridor ? draft.positionM : joins?.lengthM;
      if (line && end !== undefined && end > from) parts.push({ coordinates: between(line, from, end) });
    }
    map.getSource<GeoJSONSource>("slowed")?.setData(collection(parts));
  }, [map, focus, draft, linesOf, road]);

  // The lanes that are blocked.
  const blocked = JSON.stringify(draft ? [...incidents, draft] : incidents);
  useEffect(() => {
    if (!map) return;
    const parts = (JSON.parse(blocked) as Props["incidents"]).flatMap(({ corridor, positionM, blockedLanes }) => {
      const line = linesOf.get(corridor);
      const count = lanesOf(corridor, positionM);
      if (!line) return [];
      const coordinates = between(line, Math.max(0, positionM - CLOSED_M), positionM + CLOSED_M);
      return blockedLanes.map((lane) => ({ coordinates, offset: laneOffset(lane, count) }));
    });
    map.getSource<GeoJSONSource>("closed")?.setData(collection(parts));
  }, [map, blocked, linesOf, lanesOf]);

  const wanted = focus?.key;
  const seenWhole = useRef(whole);
  useEffect(() => {
    if (!map || !focus || focus.places.length === 0) return;
    // Somebody who picks lanes wants to go on with that.
    if (whole === seenWhole.current && map.getZoom() >= LANES_FROM) return;
    seenWhole.current = whole;
    const bounds = new LngLatBounds();
    for (const place of focus.places) {
      const line = linesOf.get(place.corridor);
      if (line) bounds.extend(at(line, place.positionM).point);
    }
    // It may have been hidden until now, and then it does not know its size yet.
    map.resize();
    map.fitBounds(bounds, { padding: 90, maxZoom: 14.5, duration: 700 });
    // Only for another incident, not whenever its signs change.
  }, [map, wanted, whole]);

  const gantries = useMemo(
    () =>
      road.corridors.flatMap((corridor) => {
        const line = linesOf.get(corridor.id);
        if (!line) return [];
        return corridor.gantries.map((gantry) => {
          return {
            key: gantryKey(corridor.id, gantry),
            lanes: lanesAt(corridor, gantry.positionM),
            gantry,
            ...at(line, gantry.positionM),
          };
        });
      }),
    [road, linesOf],
  );

  const drawn = () => {
    if (!map) return null;
    const zoom = map.getZoom();
    const { clientWidth: width, clientHeight: height } = map.getContainer();
    const near = gantries.flatMap((place) => {
      const { x, y } = map.project(place.point);
      if (x < -80 || y < -80 || x > width + 80 || y > height + 80) return [];
      const must = (id: string) => {
        const { by, held, marked } = signs(id);
        return id !== "" && (by === "proposed" || Boolean(held || marked) || place.key === selected);
      };
      const busy = (id: string) => id !== "" && (signs(id).by !== undefined || signs(id).dark);
      const gantry = shownOf(place.gantry, layers, must, busy);
      if (!gantry) return [];
      const ids = signsOf(gantry);
      const states = ids.map(signs);
      return [{ ...place, gantry, ids, x, y, states, used: states.some((state) => state.by) || place.key === selected }];
    });
    /** Where the signs of a place go. They stand on the left of their carriageway, so that both directions can be read. */
    const spot = ({ x, y, lanes, gantry, point, heading }: (typeof near)[number], full: boolean) => {
      const turn = (heading * Math.PI) / 180;
      const wide = zoom < LANES_FROM ? 0 : (lanePixels(zoom, point[1]) * lanes) / 2;
      const across = gantry.lanes.length * 7;
      const beside = full ? 20 + wide + across * Math.abs(Math.cos(turn)) : 5;
      return [x - Math.cos(turn) * beside, y - Math.sin(turn) * beside] as const;
    };
    // Those that a plan uses are always drawn. Another one that would cover a sign is a dot.
    const shown: Box[] = [];
    const drawnFull = new Set<string>();
    for (const place of [...near].sort((a, b) => Number(b.used) - Number(a.used))) {
      if (zoom < (place.used ? USED_FROM : ALL_FROM)) continue;
      const box = boxOf(place.gantry, spot(place, true));
      if (!place.used && shown.some((other) => overlap(box, other))) continue;
      shown.push(box);
      drawnFull.add(place.key);
    }
    return near.map((place) => {
      const { key, gantry, ids, states, used } = place;
      const full = drawnFull.has(key);
      const [left, top] = spot(place, full);
      const held = ids.filter((id) => signs(id).held);
      const state = held.length > 0 ? "hand" : states.some((s) => s.dark) ? "dark" : (states.find((s) => s.by)?.by ?? "");
      const told = `${ids.join(", ")}${held.length > 0 ? `. Set by an operator: ${held.join(", ")}` : ""}`;
      return (
        <button
          key={key}
          type="button"
          className={`${full ? "post" : "dot"} ${state} ${key === selected ? "selected" : ""}`}
          style={{ left, top, zIndex: used ? 2 : 1 }}
          title={told}
          aria-label={`Signs ${told}`}
          onClick={() => props.onSelect(key)}
        >
          {full && <GantryFace gantry={gantry} signs={signs} />}
          {held.length > 0 && <Hand />}
        </button>
      );
    });
  };

  /** The number of each lane in the middle of the map, and which way it goes. */
  const numbers = () => {
    if (!map || map.getZoom() < LANES_FROM) return null;
    const { lng, lat } = map.getCenter();
    const wide = lanePixels(map.getZoom(), lat);
    return [...linesOf.values()].flatMap((line) => {
      const { awayM, positionM } = nearest(line, [lng, lat]);
      if (awayM > 200) return [];
      const { point, heading } = at(line, positionM);
      const { x, y } = map.project(point);
      const turn = (heading * Math.PI) / 180;
      const count = lanesOf(line.corridor, positionM);
      return Array.from({ length: count }, (_, i) => {
        const right = laneOffset(i + 1, count) * wide;
        const place = { left: x + Math.cos(turn) * right, top: y + Math.sin(turn) * right };
        return (
          <span key={`${line.corridor} ${i}`} className="lane-number" style={place}>
            <i style={{ transform: `rotate(${heading}deg)` }}>↑</i>
            {i + 1}
          </span>
        );
      });
    });
  };

  /** On the right of their carriageway, because signs stand on the left. */
  const watching = () => {
    if (!map) return null;
    const zoom = map.getZoom();
    const { clientWidth: width, clientHeight: height } = map.getContainer();
    const { cameras, loops } = props.detectors;
    const all = [
      ...cameras.map((one) => {
        const state = cameraState(one);
        return { ...one.camera, id: one.camera.cameraId, kind: "camera", state, says: CAMERA_STATES[state], news: state === "sees" };
      }),
      ...loops.map((one) => {
        const state = loopsState(one);
        return { ...one, id: one.stationId, kind: "loops", state, says: LOOPS_STATES[state], news: state === "congested" };
      }),
    ];
    return all.map(({ id, kind, corridor, positionM, state, says, news }) => {
      const line = linesOf.get(corridor);
      if (!line || (zoom < DETECTORS_FROM && !news && id !== props.detector)) return null;
      // Nobody may miss what a detector reports because of a filter.
      const wanted = layers[kind === "camera" ? "camera" : "loops"] && !layers.busy;
      if (!wanted && !news && id !== props.detector) return null;
      const { point, heading } = at(line, positionM);
      const { x, y } = map.project(point);
      if (x < -20 || y < -20 || x > width + 20 || y > height + 20) return null;
      const turn = (heading * Math.PI) / 180;
      const beside = 14 + (zoom < LANES_FROM ? 0 : (lanePixels(zoom, point[1]) * lanesOf(corridor, positionM)) / 2);
      const style = { left: x + Math.cos(turn) * beside, top: y + Math.sin(turn) * beside, zIndex: news ? 3 : 1 };
      return (
        <button
          key={id}
          type="button"
          className={`detector ${kind} ${state} ${id === props.detector ? "selected" : ""}`}
          style={style}
          title={`${id}: ${says}`}
          aria-label={`${kind === "camera" ? "Camera" : "Road loops"} ${id}: ${says}`}
          onClick={() => props.onDetector(id)}
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d={kind === "camera" ? "M3 7h11v10H3zM14 11l7-4v10l-7-4z" : "M5 5h14v14H5zM9 9h6v6H9z"} />
          </svg>
        </button>
      );
    });
  };

  const spotOf = (place: Place) => {
    const line = linesOf.get(place.corridor);
    if (!map || !line) return undefined;
    const { x, y } = map.project(at(line, place.positionM).point);
    return { left: x, top: y };
  };
  const draftSpot = draft && spotOf(draft);

  return (
    <div className="map">
      <div ref={box} className="canvas" />
      <div className="over" onWheel={(event) => map?.getCanvas().dispatchEvent(new WheelEvent("wheel", event.nativeEvent))}>
        {numbers()}
        {watching()}
        {drawn()}
        {incidents.map((incident) => {
          const style = spotOf(incident);
          const name = `${kindName(incident.kind)} at ${distance(incident.positionM)}`;
          return (
            style && (
              <button
                key={incident.incidentId}
                type="button"
                className={`pin known ${incident.incidentId === props.chosen ? "selected" : ""}`}
                style={style}
                title={name}
                aria-label={name}
                onClick={() => props.onIncident(incident.incidentId)}
              >
                !
              </button>
            )
          );
        })}
        {props.exits.map((exit) => (
          <span key={`${exit.corridor} ${exit.positionM}`} className="exit" style={spotOf(exit)}>
            EXIT <small>{exit.name}</small>
          </span>
        ))}
        {draftSpot && (
          <span className="pin draft" style={draftSpot}>
            !
          </span>
        )}
        {hover && (
          <span className="hint" style={{ left: Math.max(hover.x, 170), top: hover.y - 24 }}>
            {hover.text}
          </span>
        )}
      </div>
    </div>
  );
}
