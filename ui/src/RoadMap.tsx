// The map: the road, its signs, and the place of the incident.

import { useEffect, useMemo, useRef, useState } from "react";
import { type GeoJSONSource, LngLatBounds, Map as MapLibre, NavigationControl, ScaleControl, setWorkerUrl } from "maplibre-gl";
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url";
import "maplibre-gl/dist/maplibre-gl.css";
import type { Gantry, Road } from "./api";
import { GantryFace, type Signs } from "./faces";
import { type Line, type LngLat, at, between } from "./geometry";
import { signsOf } from "./words";

setWorkerUrl(workerUrl);

export interface Place {
  corridor: string;
  positionM: number;
}

/** From here on every gantry is drawn. Further out, only those that a plan or a proposal uses. */
const ALL_FROM = 13.5;
const USED_FROM = 10.5;

interface Props {
  road: Road;
  map: Map<string, Line>;
  signs: Signs;
  /** Where something has happened. */
  incidents: Place[];
  draft?: Place;
  /** The signs of the proposal, to bring into view. */
  focus?: { key: string; places: Place[] };
  selected?: string;
  streets: boolean;
  /** `nearM` is how far a click may be from the road at this zoom. */
  onPick: (point: LngLat, nearM: number) => void;
  onSelect: (gantry: string) => void;
}

const collection = (parts: LngLat[][]) => ({
  type: "FeatureCollection" as const,
  features: parts.map((coordinates) => ({
    type: "Feature" as const,
    properties: {},
    geometry: { type: "LineString" as const, coordinates },
  })),
});

export const gantryKey = (corridor: string, gantry: Gantry) => `${corridor}@${gantry.positionM}`;

export function RoadMap(props: Props) {
  const { road, map: linesOf, signs, incidents, draft, focus, selected, streets } = props;
  const box = useRef<HTMLDivElement>(null);
  const [map, setMap] = useState<MapLibre>();
  // Grows with each frame in which the map moved, so that the signs move with it.
  const [, moved] = useState(0);
  const pick = useRef(props.onPick);
  pick.current = props.onPick;

  useEffect(() => {
    const all = [...linesOf.values()];
    const bounds = new LngLatBounds();
    // The end near Adelaide has nearly all of the signs.
    for (const line of all) {
      line.points.forEach((point) => point[0] < 138.76 && bounds.extend(point));
    }
    const map = new MapLibre({
      container: box.current!,
      bounds,
      fitBoundsOptions: { padding: 50 },
      dragRotate: false,
      pitchWithRotate: false,
      maxZoom: 18,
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
            data: collection(all.map((line) => line.points)),
            attribution: "Road: Government of South Australia, CC BY",
          },
          slowed: { type: "geojson", data: collection([]) },
        },
        layers: [
          { id: "ground", type: "background", paint: { "background-color": "#171c22" } },
          {
            id: "streets",
            type: "raster",
            source: "streets",
            paint: { "raster-saturation": -0.85, "raster-brightness-max": 0.45, "raster-contrast": 0.1 },
          },
          {
            id: "edge",
            type: "line",
            source: "road",
            layout: { "line-cap": "round", "line-join": "round" },
            paint: { "line-color": "#0b0e12", "line-width": ["interpolate", ["linear"], ["zoom"], 9, 4, 16, 14] },
          },
          {
            id: "road",
            type: "line",
            source: "road",
            layout: { "line-cap": "round", "line-join": "round" },
            paint: { "line-color": "#8fa3b8", "line-width": ["interpolate", ["linear"], ["zoom"], 9, 2, 16, 9] },
          },
          {
            id: "slowed",
            type: "line",
            source: "slowed",
            layout: { "line-cap": "round", "line-join": "round" },
            paint: { "line-color": "#f2a33a", "line-width": ["interpolate", ["linear"], ["zoom"], 9, 3, 16, 9] },
          },
        ],
      },
    });
    map.touchZoomRotate.disableRotation();
    map.addControl(new NavigationControl({ showCompass: false }), "top-right");
    map.addControl(new ScaleControl(), "bottom-left");
    map.on("click", ({ point, lngLat }) => {
      const near = map.unproject([point.x + 25, point.y]).distanceTo(lngLat);
      pick.current([lngLat.lng, lngLat.lat], Math.max(near, 100));
    });
    const frame = () => moved((n) => n + 1);
    map.on("move", frame);
    map.on("resize", frame);
    map.on("load", () => setMap(map));
    return () => {
      setMap(undefined);
      map.remove();
    };
  }, [linesOf]);

  useEffect(() => {
    map?.setLayoutProperty("streets", "visibility", streets ? "visible" : "none");
  }, [map, streets]);

  // The road between the first sign of the proposal and the incident.
  useEffect(() => {
    if (!map) return;
    const parts: LngLat[][] = [];
    const first = new Map<string, number>();
    for (const { corridor, positionM } of focus?.places ?? []) {
      first.set(corridor, Math.min(positionM, first.get(corridor) ?? Infinity));
    }
    for (const [corridor, from] of first) {
      const line = linesOf.get(corridor);
      const joins = road.corridors.find((c) => c.id === corridor)?.joins;
      const end = corridor === draft?.corridor ? draft.positionM : joins?.lengthM;
      if (line && end !== undefined && end > from) parts.push(between(line, from, end));
    }
    map.getSource<GeoJSONSource>("slowed")?.setData(collection(parts));
  }, [map, focus, draft, linesOf, road]);

  const wanted = focus?.key;
  useEffect(() => {
    if (!map || !focus || focus.places.length === 0) return;
    const bounds = new LngLatBounds();
    for (const place of focus.places) {
      const line = linesOf.get(place.corridor);
      if (line) bounds.extend(at(line, place.positionM).point);
    }
    map.fitBounds(bounds, { padding: 90, maxZoom: 14.5, duration: 700 });
    // Only for another incident, not whenever its signs change.
  }, [map, wanted]);

  const gantries = useMemo(
    () =>
      road.corridors.flatMap((corridor) => {
        const line = linesOf.get(corridor.id);
        if (!line) return [];
        return corridor.gantries.map((gantry) => ({
          key: gantryKey(corridor.id, gantry),
          gantry,
          ids: signsOf(gantry),
          ...at(line, gantry.positionM),
        }));
      }),
    [road, linesOf],
  );

  const drawn = () => {
    if (!map) return null;
    const zoom = map.getZoom();
    const { clientWidth: width, clientHeight: height } = map.getContainer();
    return gantries.map(({ key, gantry, ids, point, heading }) => {
      const { x, y } = map.project(point);
      if (x < -80 || y < -80 || x > width + 80 || y > height + 80) return null;
      const states = ids.map(signs);
      const used = states.some((state) => state.by);
      const full = zoom >= ALL_FROM || (used && zoom >= USED_FROM);
      // Signs stand on the left of their carriageway, so that both directions can be read.
      const turn = (heading * Math.PI) / 180;
      const away = full ? 20 + gantry.lanes.length * 7 * Math.abs(Math.cos(turn)) : 5;
      const left = [x - Math.cos(turn) * away, y - Math.sin(turn) * away] as const;
      const state = states.some((s) => s.dark) ? "dark" : (states.find((s) => s.by)?.by ?? "");
      return (
        <button
          key={key}
          type="button"
          className={`${full ? "post" : "dot"} ${state} ${key === selected ? "selected" : ""}`}
          style={{ left: left[0], top: left[1], zIndex: used ? 2 : 1 }}
          title={full ? undefined : ids.join(", ")}
          aria-label={`Signs ${ids.join(", ")}`}
          onClick={() => props.onSelect(key)}
        >
          {full && <GantryFace gantry={gantry} signs={signs} />}
        </button>
      );
    });
  };

  const pin = (place: Place, kind: string, key: string) => {
    const line = linesOf.get(place.corridor);
    if (!map || !line) return null;
    const { x, y } = map.project(at(line, place.positionM).point);
    return (
      <span key={key} className={`pin ${kind}`} style={{ left: x, top: y }}>
        !
      </span>
    );
  };

  return (
    <div className="map">
      <div ref={box} className="canvas" />
      <div className="over">
        {drawn()}
        {incidents.map((place, i) => pin(place, "known", `known${i}`))}
        {draft && pin(draft, "draft", "draft")}
      </div>
    </div>
  );
}
