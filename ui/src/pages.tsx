// The pages with tables.

import { Fragment, type ReactNode, useCallback, useState } from "react";
import { type Site, useEvery } from "./App";
import type { SiteNode } from "./api";
import { Face } from "./faces";
import { endPlan, progressText } from "./Operations";
import { Override } from "./Override";
import { BY_NAMES, HEALTH_NAMES, KIND_NAMES, type Kind, health, requested } from "./signs";
import { distance, kindName, lanesBlocked, lasting, named, said, sentence, signsOf } from "./words";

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
  const [open, setOpen] = useState<string>();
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
        heads={["Sign", "Type", "Place", "Field processor", "Requested", "By", "Shows now", "State", ""]}
        none="No sign is like that."
      >
        {seen.map(({ sign, device, cabinet, wants, state }) => (
          <Fragment key={sign.id}>
            <tr className={open === sign.id ? "open" : ""}>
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
                <button type="button" aria-expanded={open === sign.id} onClick={() => setOpen(open === sign.id ? undefined : sign.id)}>
                  {open === sign.id ? "Close" : "Set by hand"}
                </button>
              </td>
            </tr>
            {open === sign.id && (
              <tr className="open">
                <td colSpan={9}>
                  <Override site={site} sign={sign} />
                </td>
              </tr>
            )}
          </Fragment>
        ))}
      </Table>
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

export function IncidentsPage({ site, edit }: { site: Site; edit: (plan: string) => void }) {
  const { view, names, road } = site;
  const { busy, act, note } = useAction(site);
  const lanes = (corridor: string) => road.corridors.find((c) => c.id === corridor)?.lanes ?? 0;
  const plansOf = (incident: string) => view.plans.filter((p) => p.plan?.incidentId === incident);
  const rows = view.incidents.flatMap(({ corridor, incident }) => {
    if (!incident) return [];
    const plans = plansOf(incident.incidentId);
    return (plans.length > 0 ? plans : [undefined]).map((entry) => ({ corridor, incident, entry }));
  });
  const lonely = view.plans.filter((p) => !view.incidents.some((i) => i.incident?.incidentId === p.plan?.incidentId));
  const end = (plan: string) => act(() => endPlan(site, plan), "Ended. The signs go back to their usual values.");
  return (
    <div className="content">
      <p className="lead">
        A new incident begins with a click on the <a href="#/operations">map</a>.
      </p>
      {note}
      <Table heads={["Incident", "Place", "Closed lanes", "Plan", "Signs", "Progress", ""]} none="Nothing has happened.">
        {[
          ...rows.map(({ corridor, incident, entry }) => (
            <tr key={`${incident.incidentId} ${entry?.plan?.planId}`}>
              <td>
                <b>{kindName(incident.kind)}</b>
              </td>
              <td>
                {distance(incident.positionM)} <small>{names(corridor)}</small>
              </td>
              <td>{sentence(lanesBlocked(incident.blockedLanes, lanes(corridor)))}</td>
              <td>{entry?.plan?.planId ?? "None"}</td>
              <td>{entry?.plan?.signs.length ?? 0}</td>
              <td className={entry?.progress === "PLAN_PROGRESS_PARTIAL" ? "error" : ""}>
                {entry ? progressText(entry) : "No sign shows it."}
              </td>
              <td className="actions">
                {entry?.plan ? (
                  <>
                    <button type="button" disabled={busy} onClick={() => edit(entry.plan!.planId)}>
                      Change
                    </button>
                    <button type="button" disabled={busy} onClick={() => void end(entry.plan!.planId)}>
                      End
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
                <button type="button" disabled={busy} onClick={() => void end(entry.plan!.planId)}>
                  End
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

export function RoadPage({ site }: { site: Site }) {
  const { road, map, names, view } = site;
  const version = view.status?.road;
  return (
    <div className="content">
      <p className="lead">
        Version {road.version}
        {version?.file && ", from the file of this installation"}. The administrator's program <code>caudalis road</code> loads
        another one.
      </p>
      {version?.problem && <p className="error">{version.problem}</p>}
      <Table
        heads={["Road", "Length", "Lanes", "Usual limits", "Places with signs", "Signs", "Slow-down reaches", "Joins"]}
        none="There is no road."
      >
        {road.corridors.map((corridor) => (
          <tr key={corridor.id}>
            <td>
              <b>{names(corridor.id)}</b> <small>{corridor.id}</small>
            </td>
            <td>{distance(map.get(corridor.id)?.positions.at(-1) ?? 0)}</td>
            <td>{corridor.lanes}</td>
            <td>
              {[corridor.normalKmh, ...corridor.limits.map((limit) => limit.kmh)]
                .filter((kmh, i, all) => kmh !== all[i - 1])
                .join(" → ")}
            </td>
            <td>{corridor.gantries.length}</td>
            <td>{corridor.gantries.reduce((sum, gantry) => sum + signsOf(gantry).length, 0)}</td>
            <td>{corridor.maxDistanceM ? distance(corridor.maxDistanceM) : "No limit"}</td>
            <td>
              {corridor.joins ? `${names(corridor.joins.corridor)} at ${distance(corridor.joins.positionM)}` : "–"}
            </td>
          </tr>
        ))}
      </Table>
    </div>
  );
}
