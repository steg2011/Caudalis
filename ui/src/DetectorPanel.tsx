// A camera or a station of road loops that somebody has selected on the map.

import { titled } from "./alarms";
import type { Site } from "./App";
import { CAMERA_STATES, LOOPS_STATES, type Suspected, cameraState, loopsState, suspected } from "./detectors";
import { distance, lasting, named, percent } from "./words";

interface Props {
  site: Site;
  id: string;
  /** Somebody is working on a plan already. */
  busy: boolean;
  report: (at: Suspected, why: string) => void;
  close: () => void;
}

export function DetectorPanel({ site, id, busy, report, close }: Props) {
  const camera = site.detectors.cameras.find((one) => one.camera.cameraId === id);
  const loops = site.detectors.loops.find((one) => one.stationId === id);
  const at = camera?.camera ?? loops;
  if (!at) return null;
  const roads = [...site.map.values()].map((line): [string, string] => [line.corridor, line.name]);
  const alarms = site.alarms.filter((alarm) => alarm.endedMs === "0" && alarm.deviceIds.includes(id));
  return (
    <section>
      <h3>
        {camera ? "Camera" : "Road loops"} {id}
        <button type="button" className="plain" aria-label="Close" onClick={close}>
          ×
        </button>
      </h3>
      <p>
        {site.names(at.corridor)}, {distance(at.positionM)}
      </p>
      <p>
        <b>{camera ? CAMERA_STATES[cameraState(camera)] : LOOPS_STATES[loopsState(loops!)]}</b>
        {loops?.last && !loops.silent && (
          <>
            {" "}
            {loops.last.vehicles > 0 && `at ${loops.last.speedKmh} km/h, `}
            {loops.last.vehicles} vehicles in 10 s, occupied {percent(loops.last.occupancyPermille)},{" "}
            {lasting(Number(loops.heardMsAgo))}
          </>
        )}
      </p>
      {alarms.map((alarm) => {
        const suspect = suspected(alarm);
        const text = named(alarm.detail, roads);
        return (
          <p key={alarm.key}>
            {text || titled(alarm)}{" "}
            {suspect && (
              <button type="button" className="main" disabled={busy} onClick={() => report(suspect, text)}>
                Make an incident
              </button>
            )}
          </p>
        );
      })}
    </section>
  );
}
