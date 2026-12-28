// The pages with tables.

import { type ReactNode, useCallback, useState } from "react";
import { type Site, useEvery } from "./App";
import type { Corridor, SiteNode } from "./api";
import { type Line, along } from "./geometry";
import { type Request, progressText } from "./Operations";
import { lanesAt, stretches } from "./road";
import { type Row, Table } from "./Table";
import { distance, kindName, lanesBlocked, lasting, normalAt, sentence } from "./words";

/** Runs what somebody asked for, and tells what came of it. */
export function useAction(site: Site) {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const act = async (action: () => Promise<unknown>, done = "") => {
    setBusy(true);
    setNote("");
    try {
      const told = await action();
      setNote(typeof told === "string" ? told : done);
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
      <Table heads={["Server", "Site", "Role", "Last heard", "Event log", "Release", "Road version", "State"]} none="Loading…" rows={nodes.map((node) => {
          const here = node.answers || heard(node);
          const controls = node.answers && status?.inControl;
          const role = !here ? "–" : controls ? "In control" : "Standby";
          const log = !here ? "–" : node.complete ? "Complete" : "Catching up";
          const state = !here ? "Not heard" : node.ready ? "Ready" : "Not ready";
          const ago = node.heardMsAgo === undefined ? undefined : Number(node.heardMsAgo);
          const by = [node.nodeId, node.siteId, role, ago, log, node.release, node.roadVersion, state];
          return { key: node.nodeId, by, row: (
            <tr>
              <td>
                <b>{node.nodeId}</b> {node.answers && <small>answers you</small>}
              </td>
              <td>{node.siteId.toUpperCase()}</td>
              <td>{role}</td>
              <td>{node.heardMsAgo === undefined ? "Never" : lasting(Number(node.heardMsAgo))}</td>
              <td>{log}</td>
              <td>{node.release || "–"}</td>
              <td>
                {node.roadVersion} {node.roadProblem && <span className="error">{node.roadProblem}</span>}
              </td>
              <td>
                <span className={!here ? "chip bad" : node.ready ? "chip ok" : "chip wait"}>
                  {state}
                </span>
              </td>
            </tr>
          ) };
        })} />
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
      <Table heads={["Incident", "Place", "Lanes", "Plan", "Signs", "Progress", ""]} none="Nothing has happened." rows={[
          ...rows.map(({ corridor, incident, entry }): Row => ({ key: `${incident.incidentId} ${entry?.plan?.planId}`, by: [
            kindName(incident.kind),
            `${names(corridor)} ${incident.positionM}`,
            incident.blockedLanes.length,
            entry?.plan?.planId,
            entry?.plan?.signs.length ?? 0,
            entry ? progressText(entry) : "No sign shows it.",
          ], row: (
            <tr>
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
          ) })),
          ...lonely.map((entry): Row => ({ key: entry.plan?.planId ?? "", by: [undefined, undefined, undefined, entry.plan?.planId, entry.plan?.signs.length, progressText(entry)], row: (
            <tr>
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
          ) })),
        ]} />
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
        rows={inOrder.map(([name, corridors]) => {
          const ids = new Set(corridors.map(({ corridor }) => corridor.id));
          const isRamp = (corridor: Corridor) => ids.has(touches(corridor)?.corridor ?? "");
          const ways = corridors.filter(({ corridor }) => !isRamp(corridor));
          const rampsOf = (id: string) =>
            corridors.map(({ corridor }) => corridor).filter((ramp) => isRamp(ramp) && wayOf(ramp) === id);
          const wholes = ways.map(({ corridor }) => wholeOf(corridor));
          const lengthM = Math.max(...wholes.map(({ fromM, toM }) => toM - fromM));
          const parts = corridors.map(({ corridor }) => wholeOf(corridor));
          const most = (values: number[]) => Math.max(...values);
          const lanes = most(parts.flatMap(({ corridor, fromM, toM }) => stretches(corridor, fromM, toM).map((part) => part.lanes)));
          const limit = most(corridors.flatMap(({ corridor }) => [corridor.normalKmh, ...corridor.limits.map((one) => one.kmh)]));
          const gantries = corridors.flatMap(({ corridor }) => corridor.gantries);
          const count = (of: (gantry: Corridor["gantries"][number]) => number) => gantries.reduce((all, one) => all + of(one), 0);
          const by = [name, undefined, lengthM, lanes, limit, count((g) => g.speeds.length), count((g) => g.lanes.length), count((g) => (g.message ? 1 : 0))];
          return { key: name, by, row: [
            <tr key={name} className="road-row">
              <td>{folder(name, name, ways.length === 2 ? "both carriageways" : `${ways.length} carriageways`)}</td>
              <PartCells parts={parts} longM={lengthM} />
              {show(name, wholes)}
            </tr>,
            ...(closed.has(name) ? [] : ways.flatMap(({ corridor, line }) => rowsOf(corridor, line, rampsOf(corridor.id)))),
          ] };
        })}
      />
    </div>
  );
}
