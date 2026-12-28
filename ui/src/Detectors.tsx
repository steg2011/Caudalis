// The page of incident detection cameras and road loops (spec 045).

import { useState } from "react";
import type { Site } from "./App";
import type { Place } from "./api";
import { CAMERA_STATES, type CameraState, LOOPS_STATES, type LoopsState, cameraState, loopsState, sight } from "./detectors";
import type { Request } from "./Operations";
import { Table } from "./Table";
import { distance, lasting, percent } from "./words";

const LOOKS: Record<CameraState | LoopsState, string> = {
  sees: "bad",
  calm: "ok",
  off: "wait",
  unknown: "wait",
  congested: "bad",
  free: "ok",
  silent: "wait",
  never: "",
};

/** Those that need somebody first. */
const ORDER = Object.keys(LOOKS).sort((a, b) => rank(a) - rank(b));
function rank(state: string) {
  return ["bad", "wait", "", "ok"].indexOf(LOOKS[state as keyof typeof LOOKS]);
}

const State = ({ state }: { state: CameraState | LoopsState }) => (
  <span className={`chip ${LOOKS[state]}`}>{{ ...CAMERA_STATES, ...LOOPS_STATES }[state]}</span>
);

export function DetectorsPage({ site, onMap }: { site: Site; onMap: (request: Request) => void }) {
  const [loops, setLoops] = useState(false);
  const [problems, setProblems] = useState(false);
  const [find, setFind] = useState("");
  const { detectors, names } = site;
  const words = find.trim().toLowerCase();
  const wanted = (state: CameraState | LoopsState, ...texts: string[]) =>
    (!problems || !["ok", ""].includes(LOOKS[state])) && texts.join(" ").toLowerCase().includes(words);
  const first = <T extends { state: string }>(rows: T[]) => rows.sort((a, b) => ORDER.indexOf(a.state) - ORDER.indexOf(b.state));

  const cameras = first(
    detectors.cameras
      .map((one) => ({ ...one.camera, source: one.source, state: cameraState(one) }))
      .filter((one) => wanted(one.state, one.cameraId, names(one.corridor), ...one.detections.map(sight))),
  );
  const stations = first(
    detectors.loops
      .map((one) => ({ ...one, state: loopsState(one) }))
      .filter((one) => wanted(one.state, one.stationId, names(one.corridor), one.fieldProcessorId)),
  );
  const show = (name: string, { corridor, positionM }: Pick<Place, "corridor" | "positionM">) => (
    <button type="button" onClick={() => onMap({ what: "show", name, detector: name, places: [{ corridor, positionM }] })}>
      Show on the map
    </button>
  );
  const troubled = detectors.sources.filter((source) => source.problem !== "");
  return (
    <div className="content">
      <div className="filters">
        <button type="button" aria-pressed={!loops} onClick={() => setLoops(false)}>
          Cameras <small>{detectors.cameras.length}</small>
        </button>
        <button type="button" aria-pressed={loops} onClick={() => setLoops(true)}>
          Road loops <small>{detectors.loops.length}</small>
        </button>
        <label className="check">
          <input type="checkbox" checked={problems} onChange={(event) => setProblems(event.target.checked)} /> Only those that report something or fail
        </label>
        <input type="search" placeholder="Find" aria-label="Find" value={find} onChange={(event) => setFind(event.target.value)} />
      </div>
      {!loops &&
        troubled.map((source) => (
          <p key={source.name} className="error" role="alert">
            What the cameras of “{source.name}” see is not known: {source.problem}
          </p>
        ))}
      {loops ? (
        <Table heads={["Station", "Where", "State", "Speed", "Vehicles in 10 s", "Occupied", "Measured", "Field processor", ""]} none="No road loops are like that." rows={stations.map((one) => ({ key: one.stationId, by: [
            one.stationId,
            `${names(one.corridor)} ${one.positionM}`,
            LOOPS_STATES[one.state],
            one.last && one.last.vehicles > 0 ? one.last.speedKmh : undefined,
            one.last?.vehicles,
            one.last?.occupancyPermille,
            one.last ? Number(one.heardMsAgo) : undefined,
            one.fieldProcessorId,
          ], row: (
            <tr>
              <td className="when">
                <b>{one.stationId}</b>
              </td>
              <td>
                {names(one.corridor)}, {distance(one.positionM)}
                <small className="told">{one.lanes === 1 ? "1 lane" : `${one.lanes} lanes`}</small>
              </td>
              <td>
                <State state={one.state} />
              </td>
              <td className="when">{one.last && one.last.vehicles > 0 ? `${one.last.speedKmh} km/h` : "–"}</td>
              <td>{one.last ? one.last.vehicles : "–"}</td>
              <td>{one.last ? percent(one.last.occupancyPermille) : "–"}</td>
              <td className="when">{one.last ? lasting(Number(one.heardMsAgo)) : "–"}</td>
              <td>{one.fieldProcessorId || "–"}</td>
              <td className="actions">{show(one.stationId, one)}</td>
            </tr>
          ) }))} />
      ) : (
        <Table heads={["Camera", "Where", "State", "What it sees", "Read by", ""]} none={detectors.cameras.length === 0 ? "No integration has told of cameras." : "No camera is like that."} rows={cameras.map((one) => ({ key: `${one.source} ${one.cameraId}`, by: [
            one.cameraId,
            `${names(one.corridor)} ${one.positionM}`,
            CAMERA_STATES[one.state],
            one.state === "unknown" ? undefined : one.detections.map(sight).join(", "),
            one.source,
          ], row: (
            <tr>
              <td className="when">
                <b>{one.cameraId}</b>
              </td>
              <td>
                {names(one.corridor)}, {distance(one.positionM)}
              </td>
              <td>
                <State state={one.state} />
              </td>
              <td>{(one.state !== "unknown" && one.detections.map(sight).join(", ")) || "–"}</td>
              <td>{one.source}</td>
              <td className="actions">{show(one.cameraId, one)}</td>
            </tr>
          ) }))} />
      )}
    </div>
  );
}
