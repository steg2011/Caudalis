// The pages with tables.

import { Fragment, type ReactNode, useCallback, useState } from "react";
import { type Site, useEvery } from "./App";
import type { Corridor, SiteNode } from "./api";
import { Face } from "./faces";
import { type Line, METRES_NEAR, along } from "./geometry";
import { type Request, progressText } from "./Operations";
import { Override } from "./Override";
import { lanesAt, stretches } from "./road";
import { BY_NAMES, HEALTH_NAMES, KIND_NAMES, type Kind, type Sign, around, health, requested } from "./signs";
import { distance, kindName, lanesBlocked, lasting, named, normalAt, said, sentence } from "./words";

function Table({ heads, children, none }: { heads: string[]; children: ReactNode[]; none: string }) {
  return (
    <div className="scroll">
      <table>
        <thead>
          <tr>
            {heads.map((head) => (
              <th key={head}>{head}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {children.length > 0 ? (
            children
          ) : (
            <tr>
              <td colSpan={heads.length} className="empty">
                {none}
              </td>
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

/** Runs what somebody asked for, and tells what came of it. */
function useAction(site: Site) {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const act = async (action: () => Promise<unknown>, done = "") => {
    setBusy(true);
    setNote("");
    try {
      await action();
      setNote(done);
    } catch (error) {
      setNote(`Not done: ${(error as Error).message}`);
    }
    await site.look();
    setBusy(false);
  };
  const shown = note && (
    <p className={note.startsWith("Not done") ? "error" : "tip"} role="alert">
      {note}
    </p>
  );
  return { busy, act, note: shown };
}

type Show = "all" | "problems" | "hand" | "plan";

export function SignsPage({ site, find: first }: { site: Site; find: string }) {
  const [find, setFind] = useState(first);
  const [kind, setKind] = useState<Kind | "">("");
  const [show, setShow] = useState<Show>("all");
  const [open, setOpen] = useState<{ id: string; what: "hand" | "group" }>();
  const toggle = (id: string, what: "hand" | "group") =>
    setOpen(open?.id === id && open.what === what ? undefined : { id, what });
  const devices = new Map(site.view.devices.map((d) => [d.report?.deviceId ?? "", d]));
  const cabinetOf = new Map(site.cabinets.flatMap((c) => c.devices.map((id) => [id, c.fieldProcessorId])));
  const rows = [...site.signs.values()].map((sign) => {
    const device = devices.get(sign.id);
    return { sign, device, cabinet: cabinetOf.get(sign.id) ?? "–", wants: requested(device, sign), state: health(device, sign) };
  });
  const shows: Record<Show, (row: (typeof rows)[number]) => boolean> = {
    all: () => true,
    problems: (row) => row.state !== "ok",
    hand: (row) => row.wants.by === "operator" || row.wants.by === "cabinet",
    plan: (row) => row.wants.by === "plan",
  };
  const words = find.trim().toLowerCase();
  const seen = rows.filter(
    (row) =>
      shows[show](row) &&
      (kind === "" || row.sign.kind === kind) &&
      `${row.sign.id} ${row.cabinet} ${site.names(row.sign.corridor.id)}`.toLowerCase().includes(words),
  );
  const tab = (id: Show, name: string) => (
    <button key={id} type="button" aria-pressed={show === id} onClick={() => setShow(id)}>
      {name} <small>{rows.filter(shows[id]).length}</small>
    </button>
  );
  return (
    <div className="content">
      <div className="filters">
        {tab("all", "All")}
        {tab("problems", "Problems")}
        {tab("hand", "Set by hand")}
        {tab("plan", "In a plan")}
        <select aria-label="Type" value={kind} onChange={(event) => setKind(event.target.value as Kind | "")}>
          <option value="">Every type</option>
          {Object.entries(KIND_NAMES).map(([id, name]) => (
            <option key={id} value={id}>
              {name}
            </option>
          ))}
        </select>
        <input
          type="search"
          placeholder="Find a sign, road or field processor"
          aria-label="Find"
          value={find}
          onChange={(event) => setFind(event.target.value)}
        />
      </div>
      <Table
        heads={["Sign", "Type", "Place", "Acts together with", "Field processor", "Requested", "By", "Shows now", "State", ""]}
        none="No sign is like that."
      >
        {seen.map(({ sign, device, cabinet, wants, state }) => (
          <Fragment key={sign.id}>
            <tr className={open?.id === sign.id ? "open" : ""}>
              <td>
                <b>{sign.id}</b>
              </td>
              <td>
                {KIND_NAMES[sign.kind]}
                {sign.lane && <small> lane {sign.lane}</small>}
              </td>
              <td>
                {distance(sign.positionM)} <small>{site.names(sign.corridor.id)}</small>
              </td>
              <td>
                {sign.group.filter((id) => id !== sign.id).join(", ") || "–"}
                {sign.byHand && <small> set by hand</small>}
              </td>
              <td>{cabinet}</td>
              <td>{said(wants.value)}</td>
              <td>
                <span className={`chip ${wants.by}`}>{BY_NAMES[wants.by]}</span>
              </td>
              <td>
                <Face
                  id={sign.id}
                  kind={sign.kind}
                  shown={{ value: device?.report?.output, dark: state === "fault" || state === "silent" }}
                />
              </td>
              <td>
                <span className={`chip ${state === "ok" ? "ok" : state === "changing" ? "wait" : "bad"}`} title={device?.report?.refusal?.reason}>
                  {HEALTH_NAMES[state]}
                </span>
              </td>
              <td className="actions">
                {sign.kind === "speed" && (
                  <button type="button" aria-expanded={open?.id === sign.id && open.what === "group"} onClick={() => toggle(sign.id, "group")}>
                    Group
                  </button>
                )}
                <button type="button" aria-expanded={open?.id === sign.id && open.what === "hand"} onClick={() => toggle(sign.id, "hand")}>
                  Set by hand
                </button>
              </td>
            </tr>
            {open?.id === sign.id && (
              <tr className="open">
                <td colSpan={10}>
                  {open.what === "group" ? (
                    <GroupEditor key={sign.group.join()} site={site} sign={sign} />
                  ) : (
                    <Override site={site} sign={sign} />
                  )}
                </td>
              </tr>
            )}
          </Fragment>
        ))}
      </Table>
    </div>
  );
}

/** Which speed signs act together with this one (spec 036). */
function GroupEditor({ site, sign }: { site: Site; sign: Sign }) {
  const [together, setTogether] = useState(sign.group);
  const { busy, act, note } = useAction(site);
  const near = around(site.signs, sign).filter(
    (other, i) => together.includes(other.id) || (i < 8 && Math.abs(other.positionM - sign.positionM) <= METRES_NEAR),
  );
  const chosen = [sign, ...near].filter((other) => together.includes(other.id)).sort((a, b) => a.positionM - b.positionM);
  const ids = chosen.map((other) => other.id);
  const changed = ids.length !== sign.group.length || ids.some((id) => !sign.group.includes(id));
  if (!site.road.canChangeGroups) {
    return (
      <div className="override">
        <p>
          The servers of this installation cannot write a version of the road themselves. An administrator changes a group
          with this command, which makes a new version. <code>ungroup</code> goes back to the distance.
        </p>
        <code>caudalis config group {sign.group.join(" ")}</code>
      </div>
    );
  }
  return (
    <div className="override">
      <p>
        Signs that act together are given the same limit by every plan. Each is still a device of its own. These are the
        nearest on {site.names(sign.corridor.id)}. Only an administrator can change this, and plans in force stay as they are.
      </p>
      <div className="picker" role="group" aria-label={`Signs that act together with ${sign.id}`}>
        {near.map((other) => {
          const away = other.positionM - sign.positionM;
          return (
            <label key={other.id} className="check">
              <input
                type="checkbox"
                checked={together.includes(other.id)}
                onChange={(event) =>
                  setTogether(event.target.checked ? [...together, other.id] : together.filter((id) => id !== other.id))
                }
              />{" "}
              {other.id}{" "}
              <small>
                {away === 0 ? "at the same place" : `${distance(Math.abs(away))} ${away < 0 ? "before" : "after"}`}
              </small>
            </label>
          );
        })}
        {near.length === 0 && <span>No other speed sign is within {distance(METRES_NEAR)}.</span>}
      </div>
      <div className="do">
        <button type="button" className="main" disabled={busy || !changed} onClick={() => void act(() => site.api.setGroup(ids))}>
          {ids.length > 1 ? `Group ${ids.join(" + ")}` : `${sign.id} acts alone`}
        </button>
        <button type="button" disabled={busy || !sign.byHand} onClick={() => void act(() => site.api.setGroup([sign.id], true))}>
          Go back to the distance
        </button>
      </div>
      {note}
    </div>
  );
}

export function CabinetsPage({ site }: { site: Site }) {
  const { busy, act, note } = useAction(site);
  const devices = new Map(site.view.devices.map((d) => [d.report?.deviceId ?? "", d]));
  return (
    <div className="content">
      <p className="lead">
        A field processor stands at the road, drives the signs near it, and keeps them right when it loses every site.
      </p>
      {note}
      <Table
        heads={["Field processor", "Where", "Signs", "Not working", "Set by hand", "Last heard", "Running since", "Storage", "State", ""]}
        none="None has been heard since this server started."
      >
        {site.cabinets.map((cabinet) => {
          const signs = cabinet.devices.flatMap((id) => site.signs.get(id) ?? []);
          const bad = signs.filter((s) => ["fault", "refuses"].includes(health(devices.get(s.id), s)));
          const held = signs.filter((s) => devices.get(s.id)?.report?.slots?.operator);
          const at = signs.map((s) => s.positionM);
          const roads = [...new Set(signs.map((s) => site.names(s.corridor.id)))];
          const since = Number(cabinet.startedAtMs);
          return (
            <tr key={cabinet.fieldProcessorId}>
              <td>
                <b>{cabinet.fieldProcessorId}</b>
              </td>
              <td>
                {at.length > 0 && `${distance(Math.min(...at))} to ${distance(Math.max(...at))}`} <small>{roads.join(", ")}</small>
              </td>
              <td>{cabinet.devices.length}</td>
              <td>{bad.length > 0 ? <span className="chip bad">{bad.length}</span> : 0}</td>
              <td>{held.length}</td>
              <td>{lasting(Number(cabinet.heardMsAgo))}</td>
              <td>{since > 0 ? new Date(since).toLocaleString("en-AU") : "–"}</td>
              <td>
                <span className={cabinet.unsaved ? "chip bad" : "chip ok"}>{cabinet.unsaved ? "Cannot save" : "OK"}</span>
              </td>
              <td>
                <span className={cabinet.silent ? "chip bad" : "chip ok"}>{cabinet.silent ? "Not heard" : "Online"}</span>
              </td>
              <td className="actions">
                <a className="button" href={`#/signs?find=${encodeURIComponent(cabinet.fieldProcessorId)}`}>
                  Its signs
                </a>
                <button
                  type="button"
                  disabled={busy || held.length === 0}
                  onClick={() =>
                    void act(async () => {
                      for (const sign of held) await site.api.releaseSign(sign.id);
                    }, `Released: ${held.map((s) => s.id).join(", ")}`)
                  }
                >
                  Release overrides
                </button>
              </td>
            </tr>
          );
        })}
      </Table>
    </div>
  );
}

export function ServersPage({ site }: { site: Site }) {
  const { status } = site.view;
  const [nodes, setNodes] = useState<SiteNode[]>([]);
  const [to, setTo] = useState<string>();
  const [reason, setReason] = useState("");
  const { busy, act, note } = useAction(site);
  const { api } = site;
  useEvery(
    useCallback(async () => {
      try {
        setNodes((await api.nodes()).nodes);
      } catch {
        // The heading says that there is no connection.
      }
    }, [api]),
  );
  const sites = [...new Set(nodes.map((node) => node.siteId))];
  const heard = (node: SiteNode) => node.heardMsAgo !== undefined && Number(node.heardMsAgo) < 5_000;
  return (
    <div className="content">
      <div className="tiles">
        {sites.map((id) => {
          const there = nodes.filter((node) => node.siteId === id);
          const ready = there.filter((node) => heard(node) && node.ready).length;
          const holds = status?.siteInControl === id;
          return (
            <section key={id} className={holds ? "card holds" : "card"}>
              <h3>
                Site {id.toUpperCase()}
                <span className={holds ? "chip plan" : ready > 0 ? "chip ok" : "chip bad"}>
                  {holds ? "In control" : ready > 0 ? "Standby" : "Not available"}
                </span>
              </h3>
              <p>
                {ready} of {there.length} servers ready
              </p>
              {!holds && (
                <button type="button" disabled={busy || ready === 0 || !status?.inControl} onClick={() => setTo(id)}>
                  Hand control to site {id.toUpperCase()}
                </button>
              )}
            </section>
          );
        })}
      </div>
      {to && (
        <section className="card">
          <h3>Hand control to site {to.toUpperCase()}?</h3>
          <p>
            The signs keep what they show. Nobody can change them for about a second. It takes the role of a supervisor.
          </p>
          <label>
            Reason, only needed if the platform refuses because that site calculates something else
            <input value={reason} maxLength={500} onChange={(event) => setReason(event.target.value)} />
          </label>
          <div className="do">
            <button
              type="button"
              className="main"
              disabled={busy}
              onClick={() =>
                void act(async () => {
                  await api.handOver(to, reason.trim());
                  setTo(undefined);
                  setReason("");
                }, `Control goes to site ${to.toUpperCase()}.`)
              }
            >
              Hand over
            </button>
            <button type="button" onClick={() => setTo(undefined)}>
              Cancel
            </button>
          </div>
        </section>
      )}
      {note}
      <Table heads={["Server", "Site", "Role", "Last heard", "Event log", "Release", "Road version", "State"]} none="Loading…">
        {nodes.map((node) => {
          const here = node.answers || heard(node);
          const controls = node.answers && status?.inControl;
          return (
            <tr key={node.nodeId}>
              <td>
                <b>{node.nodeId}</b> {node.answers && <small>answers you</small>}
              </td>
              <td>{node.siteId.toUpperCase()}</td>
              <td>{!here ? "–" : controls ? "In control" : "Standby"}</td>
              <td>{node.heardMsAgo === undefined ? "Never" : lasting(Number(node.heardMsAgo))}</td>
              <td>{!here ? "–" : node.complete ? "Complete" : "Catching up"}</td>
              <td>{node.release || "–"}</td>
              <td>
                {node.roadVersion} {node.roadProblem && <span className="error">{node.roadProblem}</span>}
              </td>
              <td>
                <span className={!here ? "chip bad" : node.ready ? "chip ok" : "chip wait"}>
                  {!here ? "Not heard" : node.ready ? "Ready" : "Not ready"}
                </span>
              </td>
            </tr>
          );
        })}
      </Table>
    </div>
  );
}

export function IncidentsPage({ site, onMap }: { site: Site; onMap: (request: Request) => void }) {
  const { view, names, road } = site;
  const { busy, act, note } = useAction(site);
  const lanes = (corridor: string, positionM: number) => {
    const on = road.corridors.find((c) => c.id === corridor);
    return on ? lanesAt(on, positionM) : 0;
  };
  const plansOf = (incident: string) => view.plans.filter((p) => p.plan?.incidentId === incident);
  const rows = view.incidents.flatMap(({ corridor, incident }) => {
    if (!incident) return [];
    const plans = plansOf(incident.incidentId);
    return (plans.length > 0 ? plans : [undefined]).map((entry) => ({ corridor, incident, entry }));
  });
  const lonely = view.plans.filter((p) => !view.incidents.some((i) => i.incident?.incidentId === p.plan?.incidentId));
  const end = (plan: string) => onMap({ what: "end", plan });
  return (
    <div className="content">
      <p className="lead">
        A new incident begins with a click on the <a href="#/operations">map</a>.
      </p>
      {note}
      <Table heads={["Incident", "Place", "Lanes", "Plan", "Signs", "Progress", ""]} none="Nothing has happened.">
        {[
          ...rows.map(({ corridor, incident, entry }) => (
            <tr key={`${incident.incidentId} ${entry?.plan?.planId}`}>
              <td>
                <b>{kindName(incident.kind)}</b>
              </td>
              <td>
                {distance(incident.positionM)} <small>{names(corridor)}</small>
              </td>
              <td>{sentence(lanesBlocked(incident.blockedLanes, lanes(corridor, incident.positionM)))}</td>
              <td>{entry?.plan?.planId ?? "None"}</td>
              <td>{entry?.plan?.signs.length ?? 0}</td>
              <td className={entry?.progress === "PLAN_PROGRESS_PARTIAL" ? "error" : ""}>
                {entry ? progressText(entry) : "No sign shows it."}
              </td>
              <td className="actions">
                {entry?.plan ? (
                  <>
                    <button type="button" disabled={busy} onClick={() => onMap({ what: "change", plan: entry.plan!.planId })}>
                      Change
                    </button>
                    <button type="button" disabled={busy} onClick={() => end(entry.plan!.planId)}>
                      End…
                    </button>
                  </>
                ) : (
                  <button type="button" disabled={busy} onClick={() => void act(() => site.api.close(incident.incidentId))}>
                    Close
                  </button>
                )}
              </td>
            </tr>
          )),
          ...lonely.map((entry) => (
            <tr key={entry.plan?.planId}>
              <td colSpan={3}>Nobody knows any more what this plan was made for.</td>
              <td>{entry.plan?.planId}</td>
              <td>{entry.plan?.signs.length}</td>
              <td>{progressText(entry)}</td>
              <td className="actions">
                <button type="button" disabled={busy} onClick={() => end(entry.plan!.planId)}>
                  End…
                </button>
              </td>
            </tr>
          )),
        ]}
      </Table>
    </div>
  );
}

export function AlarmsPage({ site }: { site: Site }) {
  const [find, setFind] = useState("");
  const called = [...site.map.values()].map((line): [string, string] => [line.corridor, line.name]);
  const alarms = site.view.alarms.map((alarm) => ({ ...alarm, text: sentence(named(alarm.detail, called)) }));
  const words = find.trim().toLowerCase();
  const seen = alarms.filter((a) => `${a.kind} ${a.text} ${a.planId}`.toLowerCase().includes(words)).reverse();
  return (
    <div className="content">
      <div className="filters">
        <p>The last 1,000 alarms of the server that answers, the newest first.</p>
        <input type="search" placeholder="Find" aria-label="Find" value={find} onChange={(event) => setFind(event.target.value)} />
      </div>
      <Table heads={["Time", "Kind", "What happened", "Plan"]} none="No alarm.">
        {seen.slice(0, 200).map((alarm) => (
          <tr key={alarm.number}>
            <td className="when">{new Date(Number(alarm.atMs)).toLocaleString("en-AU")}</td>
            <td>
              <span className="chip">{sentence(alarm.kind.replaceAll("_", " "))}</span>
            </td>
            <td>{alarm.text}</td>
            <td>{alarm.planId || "–"}</td>
          </tr>
        ))}
      </Table>
    </div>
  );
}

/** What there is on a part of a corridor. */
interface Part {
  corridor: Corridor;
  fromM: number;
  toM: number;
}

const listed = (values: number[]) => values.filter((value, i) => value !== values[i - 1]).join(" → ");

/** The cells that every row of the road has, for one part or for several. */
function PartCells({ parts, longM }: { parts: Part[]; longM?: number }) {
  const one = parts.length === 1 ? parts[0] : undefined;
  const lengthM = longM ?? parts.reduce((sum, part) => sum + part.toM - part.fromM, 0);
  const lanes = parts.flatMap(({ corridor, fromM, toM }) => stretches(corridor, fromM, toM).map((part) => part.lanes));
  const limits = parts.flatMap(({ corridor, fromM, toM }) => [
    normalAt(corridor, fromM),
    ...corridor.limits.filter((limit) => limit.positionM > fromM && limit.positionM < toM).map((limit) => limit.kmh),
  ]);
  const range = (values: number[]) => {
    const [least, most] = [Math.min(...values), Math.max(...values)];
    return least === most ? `${least}` : `${least} to ${most}`;
  };
  const gantries = parts.flatMap(({ corridor, fromM, toM }) =>
    corridor.gantries.filter(({ positionM }) => positionM >= fromM && positionM < toM),
  );
  const sum = (count: (gantry: Corridor["gantries"][number]) => number) => gantries.reduce((all, g) => all + count(g), 0);
  return (
    <>
      <td className="when">{one ? `${distance(one.fromM)} to ${distance(one.toM)}` : "–"}</td>
      <td className="when">{distance(lengthM)}</td>
      <td>{one ? listed(lanes) : range(lanes)}</td>
      <td>{one ? listed(limits) : range(limits)}</td>
      <td>{sum((g) => g.speeds.length) || "–"}</td>
      <td>{sum((g) => g.lanes.length) || "–"}</td>
      <td>{sum((g) => (g.message ? 1 : 0)) || "–"}</td>
    </>
  );
}

/** The road, its carriageways, and their segments with the ramps that join there. */
export function RoadPage({ site, onMap }: { site: Site; onMap: (request: Request) => void }) {
  const { road, map, view } = site;
  // With many roads, each is folded until somebody opens it.
  const [closed, setClosed] = useState<Set<string>>(() => {
    const names = new Set([...map.values()].map((line) => line.road));
    return names.size > 2 ? names : new Set();
  });
  const version = view.status?.road;
  /** Where a ramp meets another corridor: where its traffic joins, or else where it leaves. */
  const touches = ({ id, joins }: Corridor) => {
    const leaves = map.get(id)?.leaves;
    return joins ?? (leaves && { corridor: leaves.corridor, positionM: leaves.atM });
  };
  /** The carriageway that a ramp is at the side of, also by way of another ramp. */
  const wayOf = (ramp: Corridor): string => {
    const next = road.corridors.find((c) => c.id === touches(ramp)?.corridor);
    return next && touches(next) ? wayOf(next) : (next?.id ?? "");
  };
  const wholeOf = (corridor: Corridor): Part => {
    const positions = map.get(corridor.id)?.positions;
    return { corridor, fromM: positions?.[0] ?? 0, toM: positions?.at(-1) ?? 0 };
  };
  const roads = new Map<string, { corridor: Corridor; line?: Line }[]>();
  for (const corridor of road.corridors) {
    const line = map.get(corridor.id);
    const name = line?.road || "Other roads";
    roads.set(name, [...(roads.get(name) ?? []), { corridor, line }]);
  }
  // As the map file has them, and not by the IDs of their corridors.
  const order = [...new Set([...map.values()].map((line) => line.road))];
  const inOrder = [...roads].sort(([a], [b]) => (order.indexOf(a) + 1 || Infinity) - (order.indexOf(b) + 1 || Infinity));
  const show = (name: string, parts: Part[]) => (
    <td className="actions">
      <button
        type="button"
        onClick={() =>
          onMap({
            what: "show",
            name,
            places: parts.flatMap(({ corridor, fromM, toM }) => along(corridor.id, fromM, toM)),
          })
        }
      >
        Show on the map
      </button>
    </td>
  );
  const folder = (id: string, name: string, more: string) => {
    const open = !closed.has(id);
    const change = () => {
      const next = new Set(closed);
      if (open) next.add(id);
      else next.delete(id);
      setClosed(next);
    };
    return (
      <button type="button" className="folder" aria-expanded={open} onClick={change}>
        <i aria-hidden="true">{open ? "▾" : "▸"}</i> <b>{name}</b> <small>{more}</small>
      </button>
    );
  };
  const rowsOf = (corridor: Corridor, line: Line | undefined, ramps: Corridor[]): ReactNode[] => {
    const whole = wholeOf(corridor);
    const name = line?.way ?? corridor.id;
    const starts = line?.segments ?? [];
    const segments = starts.map((segment, i) => ({ ...segment, toM: starts[i + 1]?.fromM ?? whole.toM }));
    const rampRow = (ramp: Corridor) => {
      const name = map.get(ramp.id)?.name ?? ramp.id;
      return (
        <tr key={ramp.id} className="ramp">
          <td className="deep">
            {name}{" "}
            <small>
              {ramp.joins ? "joins" : "leaves"} at {distance(touches(ramp)!.positionM)}
            </small>
          </td>
          <PartCells parts={[wholeOf(ramp)]} />
          {show(name, [wholeOf(ramp)])}
        </tr>
      );
    };
    const joinsIn = (fromM: number, toM: number) =>
      ramps
        .filter((ramp) => touches(ramp)!.positionM >= fromM && touches(ramp)!.positionM < toM)
        .sort((a, b) => touches(a)!.positionM - touches(b)!.positionM);
    const placed = new Set(segments.flatMap(({ fromM, toM }) => joinsIn(fromM, toM)));
    const reach = corridor.maxDistanceM ? `, plans reach back ${distance(corridor.maxDistanceM)}` : "";
    return [
      <tr key={corridor.id} className="way-row">
        <td className="child">
          {folder(corridor.id, name, `${segments.length} segments, ${line?.exits.length ?? 0} exits, ${ramps.filter((ramp) => ramp.joins).length} on-ramps${reach}`)}
        </td>
        <PartCells parts={[whole]} />
        {show(name, [whole])}
      </tr>,
      ...(closed.has(corridor.id)
        ? []
        : [
            ...segments.flatMap((segment) => {
              const part = { corridor, fromM: segment.fromM, toM: segment.toM };
              return [
                <tr key={`${corridor.id} ${segment.fromM}`}>
                  <td className="deep">{segment.name}</td>
                  <PartCells parts={[part]} />
                  {show(`${segment.name}, ${name}`, [part])}
                </tr>,
                ...joinsIn(segment.fromM, segment.toM).map(rampRow),
              ];
            }),
            ...ramps.filter((ramp) => !placed.has(ramp)).map(rampRow),
          ]),
    ];
  };
  return (
    <div className="content">
      <p className="lead">
        Version {road.version}
        {version?.file && ", from the file of this installation"}. The administrator's program <code>caudalis road</code> loads
        another one.
      </p>
      {version?.problem && <p className="error">{version.problem}</p>}
      <Table
        heads={["Road", "From and to", "Length", "Lanes", "Usual limits", "Speed signs", "Lane signs", "Message signs", ""]}
        none="There is no road."
      >
        {inOrder.flatMap(([name, corridors]) => {
          const ids = new Set(corridors.map(({ corridor }) => corridor.id));
          const isRamp = (corridor: Corridor) => ids.has(touches(corridor)?.corridor ?? "");
          const ways = corridors.filter(({ corridor }) => !isRamp(corridor));
          const rampsOf = (id: string) =>
            corridors.map(({ corridor }) => corridor).filter((ramp) => isRamp(ramp) && wayOf(ramp) === id);
          const wholes = ways.map(({ corridor }) => wholeOf(corridor));
          return [
            <tr key={name} className="road-row">
              <td>{folder(name, name, ways.length === 2 ? "both carriageways" : `${ways.length} carriageways`)}</td>
              <PartCells
                parts={corridors.map(({ corridor }) => wholeOf(corridor))}
                longM={Math.max(...wholes.map(({ fromM, toM }) => toM - fromM))}
              />
              {show(name, wholes)}
            </tr>,
            ...(closed.has(name) ? [] : ways.flatMap(({ corridor, line }) => rowsOf(corridor, line, rampsOf(corridor.id)))),
          ];
        })}
      </Table>
    </div>
  );
}
