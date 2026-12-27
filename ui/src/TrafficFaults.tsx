// The simulated cameras and road loops of the demonstration: what they are to see, and what fails.

import { useState } from "react";
import { type Traffic, setTraffic } from "./api";
import { distance } from "./words";

const SIGHTS: Record<string, string> = {
  collision: "Collision",
  "stopped-vehicle": "Stopped vehicle",
  "wrong-way": "Wrong-way driver",
  pedestrian: "Person on the road",
  "fallen-object": "Object on the road",
  fire: "Fire or smoke",
  congestion: "Congestion",
  "slow-traffic": "Slow traffic",
};
const LOOPS: Record<string, string> = { slow: "Slow traffic", standing: "Traffic stands", "lane-off": "Lane 1 fails", off: "Off" };

type Change = { of: "cameras" | "loops"; name: string; what: string; lanes?: number[] };

/** Everything that somebody has set, to take it back one by one. */
export function changes(now: Traffic): (Change & { text: string })[] {
  const server = now.cameraServerOff ? [{ of: "cameras" as const, name: "server", what: "off", text: "Camera server: Off" }] : [];
  const cameras = now.cameras.flatMap(({ name, off, sees }) => [
    ...(off ? [{ of: "cameras" as const, name, what: "off", text: `${name}: Off` }] : []),
    ...sees.map(({ what }) => ({ of: "cameras" as const, name, what, text: `${name}: ${SIGHTS[what] ?? what}` })),
  ]);
  const loops = now.loops.flatMap(({ name, faults }) =>
    faults.map((what) => ({ of: "loops" as const, name, what, text: `${name}: ${LOOPS[what] ?? what}` })),
  );
  return [...server, ...cameras, ...loops];
}

export function TrafficFaults({ now, act }: { now: Traffic; act: (action: () => Promise<void>) => Promise<void> }) {
  const [what, setWhat] = useState("stopped-vehicle");
  const [lanes, setLanes] = useState([1]);
  const [find, setFind] = useState("");
  const words = find.trim().toLowerCase();
  const matches = (one: { name: string; corridor: string }) => `${one.name} ${one.corridor}`.toLowerCase().includes(words);
  const set = (of: "cameras" | "loops", name: string, what: string, on: boolean, lanes?: number[]) =>
    void act(() => setTraffic(of, name, what, on, lanes));
  const search = (
    <input type="search" placeholder="Find" aria-label="Find a camera or road loops" value={find} onChange={(event) => setFind(event.target.value)} />
  );
  return (
    <>
      <section className="card">
        <h3>Incident detection cameras {search}</h3>
        <p>
          Choose what a camera is to see, and in which lanes. The platform reads the simulated camera server over OPC UA, at{" "}
          <code>{now.cameraServer}</code>.
        </p>
        <div className="filters">
          <select aria-label="What a camera is to see" value={what} onChange={(event) => setWhat(event.target.value)}>
            {Object.entries(SIGHTS).map(([id, name]) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
          </select>
          {[1, 2, 3].map((lane) => (
            <label key={lane} className="check">
              <input
                type="checkbox"
                checked={lanes.includes(lane)}
                onChange={() => setLanes(lanes.includes(lane) ? lanes.filter((l) => l !== lane) : [...lanes, lane].sort())}
              />{" "}
              Lane {lane}
            </label>
          ))}
          <button type="button" className="fault" aria-pressed={now.cameraServerOff} onClick={() => set("cameras", "server", "off", !now.cameraServerOff)}>
            Camera server off
          </button>
        </div>
        <div className="scroll tall">
          <table>
            <thead>
              <tr>
                <th>Camera</th>
                <th>Where</th>
                <th>Sees</th>
                <th className="end">Change it</th>
              </tr>
            </thead>
            <tbody>
              {now.cameras.filter(matches).map(({ name, corridor, positionM, off, sees }) => (
                <tr key={name}>
                  <td>
                    <b>{name}</b>
                  </td>
                  <td>
                    {corridor}, {distance(positionM)}
                  </td>
                  <td>{sees.map((one) => `${SIGHTS[one.what] ?? one.what}${one.lanes.length > 0 ? `, lane ${one.lanes.join(" and ")}` : ""}`).join("; ") || "–"}</td>
                  <td className="actions">
                    <button type="button" className="fault" aria-pressed={sees.some((one) => one.what === what)} onClick={() => set("cameras", name, what, !sees.some((one) => one.what === what), lanes)}>
                      {SIGHTS[what]}
                    </button>
                    <button type="button" className="fault" aria-pressed={off} onClick={() => set("cameras", name, "off", !off)}>
                      Off
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
      <section className="card">
        <h3>Road loops {search}</h3>
        <p>Each station has loops in every lane. Congestion takes about 20 seconds to be sure of.</p>
        <div className="scroll tall">
          <table>
            <thead>
              <tr>
                <th>Station</th>
                <th>Where</th>
                <th className="end">Change it</th>
              </tr>
            </thead>
            <tbody>
              {now.loops.filter(matches).map(({ name, corridor, positionM, faults }) => (
                <tr key={name}>
                  <td>
                    <b>{name}</b>
                  </td>
                  <td>
                    {corridor}, {distance(positionM)}
                  </td>
                  <td className="actions">
                    {Object.entries(LOOPS).map(([fault, title]) => (
                      <button key={fault} type="button" className="fault" aria-pressed={faults.includes(fault)} onClick={() => set("loops", name, fault, !faults.includes(fault))}>
                        {title}
                      </button>
                    ))}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </>
  );
}
