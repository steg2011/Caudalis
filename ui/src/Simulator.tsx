// What fails in the demonstration. The platform has no part in this page, so it works when no server does.

import { useCallback, useState } from "react";
import { Controller } from "./Controller";
import { useEvery } from "./App";
import { type Part, type Simulation, type Traffic, repairAll, setFault, setTraffic, simulation, traffic } from "./api";
import { TrafficFaults, changes } from "./TrafficFaults";

const FAULTS: Record<string, string> = {
  off: "Off",
  bus: "Message bus stopped",
  disk: "Disk full",
  cut: "Cut",
  dark: "Dark",
  refuses: "Refuses changes",
  local: "Set at the cabinet",
};

const GROUPS: [Part["kind"], string, string][] = [
  ["server", "Servers", "Two at each site, and a witness that breaks a tie between the sites."],
  ["link", "Network links", "Between the sites, to the witness, and from each site to each field processor."],
  ["cabinet", "Field processors", "Each drives the signs near it. Signs keep what they show while one is off."],
  ["sign", "Signs", "A fault of the sign itself, or somebody who works at it. Select a name to see the sign and its controller."],
];

export function Simulator() {
  const [now, setNow] = useState<Simulation>();
  const [cars, setCars] = useState<Traffic>();
  const [note, setNote] = useState("");
  const [find, setFind] = useState("");
  const [open, setOpen] = useState<string>();
  const look = useCallback(async () => {
    try {
      const [parts, detectors] = await Promise.all([simulation(), traffic()]);
      setNow(parts);
      setCars(detectors);
    } catch (error) {
      setNote((error as Error).message);
    }
  }, []);
  useEvery(look);
  const act = async (action: () => Promise<void>) => {
    setNote("");
    try {
      await action();
    } catch (error) {
      setNote((error as Error).message);
    }
    await look();
  };

  if (!now || !cars) return <p className="empty">{note || "Loading…"}</p>;
  const broken = now.parts.flatMap((part) => part.faults.filter((f) => f.active).map((f) => ({ part, fault: f.name })));
  const changed = changes(cars);
  const total = broken.length + changed.length;
  const searched = find.trim().toLowerCase();
  const matches = (part: Part) => `${part.name} ${part.place}`.toLowerCase().includes(searched);
  return (
    <div className="content">
      <p className="lead">
        Break parts of the simulation and watch what the platform does.{" "}
        {now.connectedTo
          ? `This interface talks to server ${now.connectedTo}, and goes on to another if that one fails.`
          : "No server runs, so nobody answers this interface."}
      </p>
      <section className="card">
        <h3>
          {total === 0 ? "Everything works" : `Changed or broken now: ${total}`}
          <button type="button" className="main" disabled={total === 0} onClick={() => void act(repairAll)}>
            Repair everything
          </button>
        </h3>
        {total > 0 && (
          <div className="chips">
            {broken.map(({ part, fault }) => (
              <button
                key={`${part.name} ${fault}`}
                type="button"
                title="Repair"
                onClick={() => void act(() => setFault(part.name, fault, false))}
              >
                {part.name}: {FAULTS[fault] ?? fault} ×
              </button>
            ))}
            {changed.map(({ of, name, what, text }) => (
              <button key={text} type="button" title="Take it back" onClick={() => void act(() => setTraffic(of, name, what, false))}>
                {text} ×
              </button>
            ))}
          </div>
        )}
        {note && (
          <p className="error" role="alert">
            {note}
          </p>
        )}
      </section>
      <TrafficFaults now={cars} act={act} />
      {open && <Controller key={open} sign={open} close={() => setOpen(undefined)} />}
      {GROUPS.map(([kind, title, about]) => {
        const parts = now.parts.filter((part) => part.kind === kind);
        const shown = kind === "sign" ? parts.filter(matches) : parts;
        return (
          <section key={kind} className="card">
            <h3>
              {title}
              {kind === "sign" && (
                <input
                  type="search"
                  placeholder="Find a sign or a field processor"
                  aria-label="Find a sign"
                  value={find}
                  onChange={(event) => setFind(event.target.value)}
                />
              )}
            </h3>
            <p>{about}</p>
            <div className={kind === "sign" ? "scroll tall" : "scroll"}>
              <table>
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>{kind === "link" ? "Connects" : kind === "sign" ? "Field processor" : "Where"}</th>
                    <th>State</th>
                    <th className="end">Break it</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((part) => {
                    const bad = part.faults.some((fault) => fault.active);
                    return (
                      <tr key={part.name}>
                        <td>
                          {kind === "sign" ? (
                            <button type="button" className="link" onClick={() => setOpen(part.name)}>
                              {part.name}
                            </button>
                          ) : (
                            <b>{part.name}</b>
                          )}
                        </td>
                        <td>{part.place}</td>
                        <td>
                          <span className={bad ? "chip bad" : "chip ok"}>{bad ? "Broken" : "Works"}</span>
                        </td>
                        <td className="actions">
                          {part.faults.map((fault) => (
                            <button
                              key={fault.name}
                              type="button"
                              className="fault"
                              aria-pressed={fault.active}
                              onClick={() => void act(() => setFault(part.name, fault.name, !fault.active))}
                            >
                              {FAULTS[fault.name] ?? fault.name}
                            </button>
                          ))}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </section>
        );
      })}
    </div>
  );
}
