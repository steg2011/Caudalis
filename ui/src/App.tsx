import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Api,
  type Corridor,
  type IncidentKind,
  type Proposal,
  Refused,
  type ReportIncident,
  type Road,
  type View,
  type Working,
  isDemo,
  setFailed,
} from "./api";
import { Face, type Shown } from "./faces";
import { type Line, type LngLat, type MapFile, lines, nearest } from "./geometry";
import { type Place, RoadMap, gantryKey } from "./RoadMap";
import { Strip } from "./Strip";
import { KINDS, conflictText, distance, kindName, laneName, lanesBlocked, named, sentence, signsOf } from "./words";

const TOKEN = "caudalis-token";

/** From the link of `just demo`, and then only in this tab. */
function givenToken(): string {
  const token = new URLSearchParams(location.hash.slice(1)).get("token");
  if (token) {
    sessionStorage.setItem(TOKEN, token);
    history.replaceState(null, "", location.pathname);
  }
  return sessionStorage.getItem(TOKEN) ?? "";
}

export function App() {
  const [token, setToken] = useState(givenToken);
  const api = useMemo(() => new Api(token), [token]);
  const [base, setBase] = useState<{ road: Road; map: Map<string, Line>; demo: boolean }>();
  const [problem, setProblem] = useState("");
  const [asks, setAsks] = useState(!token);
  const [typed, setTyped] = useState("");

  useEffect(() => {
    if (asks) return;
    let over = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = async () => {
      try {
        const [road, file, demo] = await Promise.all([
          api.road(),
          fetch("/map.geojson").then((answer) => answer.json() as Promise<MapFile>),
          isDemo(),
        ]);
        if (over) return;
        setProblem("");
        setBase({ road, map: lines(file), demo });
      } catch (error) {
        if (over) return;
        if (error instanceof Refused && error.status === 401) {
          setProblem("The platform does not know this token.");
          setAsks(true);
          return;
        }
        setProblem(`${error instanceof Error ? error.message : error} Trying again.`);
        timer = setTimeout(load, 2_000);
      }
    };
    void load();
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [api, asks]);

  if (asks) {
    return (
      <form
        className="sign-in"
        onSubmit={(event) => {
          event.preventDefault();
          sessionStorage.setItem(TOKEN, typed.trim());
          setToken(typed.trim());
          setAsks(false);
        }}
      >
        <h1>Caudalis</h1>
        {problem && <p className="error">{problem}</p>}
        <label>
          Token
          <input type="password" autoFocus value={typed} onChange={(event) => setTyped(event.target.value)} />
        </label>
        <button type="submit" className="main">
          Open
        </button>
        <p>With the demonstration, open the link that it printed. Each start has a new token.</p>
      </form>
    );
  }
  if (!base) return <p className="sign-in">{problem || "Loading the road…"}</p>;
  return <Desk api={api} {...base} onStranger={() => (setProblem("The platform was started again and has a new token."), setAsks(true))} />;
}

interface Result {
  draft: ReportIncident;
  proposal: Proposal;
  working: Working;
}

interface DeskProps {
  api: Api;
  road: Road;
  map: Map<string, Line>;
  demo: boolean;
  onStranger: () => void;
}

function Desk({ api, road, map, demo, onStranger }: DeskProps) {
  const [view, setView] = useState<View>();
  const [lost, setLost] = useState(false);
  const [draft, setDraft] = useState<ReportIncident>();
  const [result, setResult] = useState<Result>();
  const [note, setNote] = useState("");
  const [accepted, setAccepted] = useState(false);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<string>();
  const [streets, setStreets] = useState(true);

  const corridors = useMemo(() => new Map(road.corridors.map((c) => [c.id, c])), [road]);
  const called = [...map.values()].map((line): [string, string] => [line.corridor, line.name]);
  const names = (corridor: string) => map.get(corridor)?.name ?? corridor;

  const look = useCallback(async () => {
    try {
      setView(await api.view());
      setLost(false);
    } catch (error) {
      setLost(true);
      if (error instanceof Refused && error.status === 401) onStranger();
    }
  }, [api]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    let over = false;
    const next = async () => {
      await look();
      if (!over) timer = setTimeout(next, 1_000);
    };
    void next();
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [look]);

  const devices = useMemo(() => new Map(view?.devices.map((d) => [d.report?.deviceId ?? "", d])), [view]);
  const planned = useMemo(
    () => new Set(view?.plans.flatMap((p) => p.plan?.signs.map((sign) => sign.deviceId) ?? [])),
    [view],
  );

  // One request after the other, so that the last one counts, also at the platform.
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const wanted = useRef<ReportIncident>(undefined);
  wanted.current = draft;
  // What a proposal depends on besides the incident.
  const failed = [...devices.values()].filter((d) => d.report?.faulty || d.silent).map((d) => d.report?.deviceId);
  const plans = view?.plans.map((p) => p.plan?.planId) ?? [];
  const around = JSON.stringify([failed.sort(), plans.sort()]);
  const [again, setAgain] = useState(0);
  useEffect(() => {
    if (!draft) return;
    let stale = false;
    const current = () => !stale && wanted.current === draft;
    const timer = setTimeout(() => {
      queue.current = queue.current.then(async () => {
        if (!current()) return;
        try {
          const proposal = await api.propose(draft);
          const working = await api.working(proposal.proposalId);
          if (!current()) return;
          setResult({ draft, proposal, working });
          setAccepted(false);
        } catch (error) {
          if (current()) setNote(String((error as Error).message));
        }
      });
    }, 150);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [api, draft, around, again]);
  const fresh = draft && result?.draft === draft ? result : undefined;

  const change = (next: ReportIncident) => {
    setNote("");
    setDraft(next);
  };

  /** Runs what an operator asked for, after everything asked before. */
  const act = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setNote("");
    const run = queue.current.then(action);
    queue.current = run.catch(() => undefined);
    try {
      await run;
    } catch (error) {
      const outdated = error instanceof Refused && error.code === "outdated";
      if (outdated) setAgain((n) => n + 1);
      setNote(outdated ? "The road has changed meanwhile. This is the new calculation." : (error as Error).message);
    }
    await look();
    setBusy(false);
  };

  const place = (corridor: string, positionM: number): ReportIncident => {
    const lanes = corridors.get(corridor)?.lanes ?? 0;
    const same = draft && corridors.get(draft.corridor)?.lanes === lanes;
    return {
      incidentId: draft?.incidentId ?? `ui-${crypto.getRandomValues(new Uint32Array(2)).join("-")}`,
      kind: draft?.kind ?? "INCIDENT_KIND_ACCIDENT",
      corridor,
      positionM,
      blockedLanes: same ? draft.blockedLanes : lanes === 1 ? [1] : [],
    };
  };
  const picked = useRef<LngLat>(undefined);
  const pick = (point: LngLat, nearM: number) => {
    const found = [...map.values()].map((line) => ({ line, ...nearest(line, point) }));
    found.sort((a, b) => a.awayM - b.awayM);
    const first = found[0];
    if (!first || first.awayM > nearM) {
      setNote("That is not on the road. Click on one of its lines.");
      return;
    }
    // Moving an incident does not change its direction by accident.
    const kept = found.find((f) => f.line.corridor === draft?.corridor && f.awayM < first.awayM + nearM);
    const { line, positionM } = kept ?? first;
    picked.current = point;
    change(place(line.corridor, positionM));
  };
  const turn = (corridor: string) => {
    const line = map.get(corridor);
    const from = picked.current;
    if (line && from) change(place(corridor, nearest(line, from).positionM));
  };

  const drop = () => {
    const id = draft?.incidentId;
    setDraft(undefined);
    setResult(undefined);
    setReason("");
    if (!id) return;
    void act(async () => {
      try {
        await api.close(id);
      } catch (error) {
        // It never reached the platform.
        if (!(error instanceof Refused && error.status === 404)) throw error;
      }
    });
  };
  const confirm = ({ proposal, working }: Result) =>
    act(async () => {
      const id = proposal.proposalId;
      if (working.warnings.length > 0) await api.override(id, accepted, reason.trim());
      else await api.confirm(id, accepted);
      setDraft(undefined);
      setResult(undefined);
      setReason("");
    });

  const proposed = useMemo(() => new Map(fresh?.proposal.signs.map((s) => [s.deviceId, s.value])), [fresh]);
  const now = (id: string): Shown => {
    const device = devices.get(id);
    return {
      value: device?.report?.output,
      dark: !device || device.silent || device.report?.faulty === true,
      by: planned.has(id) ? "plan" : undefined,
    };
  };
  const signs = (id: string): Shown => {
    const shown = now(id);
    return proposed.has(id) ? { ...shown, value: proposed.get(id), by: "proposed" } : shown;
  };

  const focus = useMemo(() => {
    if (!fresh) return undefined;
    const used = fresh.working.signs.filter((s) => fresh.proposal.signs.some((p) => p.deviceId === s.deviceId));
    return { key: `${fresh.draft.incidentId} ${fresh.draft.corridor}`, places: [fresh.draft, ...used] };
  }, [fresh]);

  const known = (view?.incidents ?? []).filter((i) => i.incident && i.incident.incidentId !== draft?.incidentId);
  const status = view?.status;
  const on = draft && corridors.get(draft.corridor);
  const gantry = road.corridors
    .flatMap((c) => c.gantries.map((g) => ({ corridor: c, gantry: g })))
    .find((g) => gantryKey(g.corridor.id, g.gantry) === selected);

  return (
    <div className="desk">
      <header>
        <h1>Caudalis</h1>
        {demo && <span className="badge">SIMULATION · no real signs</span>}
        <span className={lost || !status?.inControl ? "state bad" : "state"}>
          {lost
            ? "No connection. What you see may be old."
            : status?.inControl
              ? `Site ${status.siteInControl.toUpperCase()} in control`
              : status?.siteInControl
                ? `Site ${status.siteInControl.toUpperCase()} has control, not this one`
                : "Nobody has control yet"}
        </span>
        <label className="streets">
          <input type="checkbox" checked={streets} onChange={(event) => setStreets(event.target.checked)} />
          Street map
        </label>
      </header>

      <main>
        <RoadMap
          road={road}
          map={map}
          signs={signs}
          incidents={known.map((i) => ({ corridor: i.corridor, positionM: i.incident!.positionM }) satisfies Place)}
          draft={draft}
          focus={focus}
          selected={selected}
          streets={streets}
          onPick={pick}
          onSelect={setSelected}
        />
        {fresh && (
          <Strip
            working={fresh.working}
            proposal={fresh.proposal}
            corridors={corridors}
            names={names}
            at={fresh.draft}
            signs={signs}
            onSelect={(corridor, positionM) => setSelected(`${corridor}@${positionM}`)}
          />
        )}
      </main>

      <aside>
        {note && (
          <p className="error" role="alert">
            {note}
          </p>
        )}
        {draft && on ? (
          <Draft
            draft={draft}
            corridor={on}
            choices={[...map.values()].filter(
              (line) =>
                line.corridor === draft.corridor ||
                (picked.current && nearest(line, picked.current).awayM < 150),
            )}
            names={called}
            change={change}
            turn={turn}
            result={fresh}
            accepted={accepted}
            setAccepted={setAccepted}
            reason={reason}
            setReason={setReason}
            busy={busy}
            confirm={confirm}
            drop={drop}
          />
        ) : (
          <section>
            <h2>New incident</h2>
            <p>Click on the road where it happened. No sign changes until you confirm.</p>
          </section>
        )}

        {gantry && (
          <section>
            <h2>
              {signsOf(gantry.gantry).length > 1 ? "Signs" : "Sign"} at {distance(gantry.gantry.positionM)}
              <button type="button" className="plain" aria-label="Close" onClick={() => setSelected(undefined)}>
                ×
              </button>
            </h2>
            <p>{names(gantry.corridor.id)}</p>
            <table>
              <tbody>
                {signsOf(gantry.gantry).map((id) => {
                  const kind = id === gantry.gantry.speed ? "speed" : id === gantry.gantry.message ? "message" : "lane";
                  const device = devices.get(id);
                  const broken = device?.report?.faulty === true;
                  return (
                    <tr key={id}>
                      <td>{id}</td>
                      <td>
                        <Face id={id} kind={kind} shown={now(id)} />
                      </td>
                      <td>{proposed.has(id) && <>→ <Face id={id} kind={kind} shown={signs(id)} /></>}</td>
                      <td>
                        {demo && (
                          <button
                            type="button"
                            onClick={() => void setFailed(id, !broken).then(look, (e: Error) => setNote(e.message))}
                          >
                            {broken ? "Repair" : "Make it fail"}
                          </button>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </section>
        )}

        <section>
          <h2>In force</h2>
          {view?.plans.length === 0 && <p>No plan. The signs show their usual values.</p>}
          {view?.plans.map(({ plan, progress, missing }) => {
            const incident = view.incidents.find((i) => i.incident?.incidentId === plan?.incidentId);
            return (
              <article key={plan?.planId}>
                <b>
                  {incident?.incident
                    ? `${kindName(incident.incident.kind)}, ${lanesBlocked(incident.incident.blockedLanes, corridors.get(incident.corridor)?.lanes ?? 3)}`
                    : `Plan ${plan?.planId}`}
                </b>
                {incident?.incident && (
                  <p>
                    {names(incident.corridor)}, at {distance(incident.incident.positionM)}
                  </p>
                )}
                <p className={progress === "PLAN_PROGRESS_PARTIAL" ? "error" : ""}>
                  {progress === "PLAN_PROGRESS_APPLIED"
                    ? `All ${plan?.signs.length} signs show it.`
                    : progress === "PLAN_PROGRESS_SENDING"
                      ? "Sending…"
                      : progress === "PLAN_PROGRESS_PARTIAL"
                        ? `These signs do not follow: ${missing.join(", ")}`
                        : "Confirmed before this node took control."}
                </p>
                <button
                  type="button"
                  disabled={busy || !plan}
                  onClick={() =>
                    void act(async () => {
                      await api.clear(plan!.planId);
                      if (incident) await api.close(plan!.incidentId);
                    })
                  }
                >
                  End it and clear the signs
                </button>
              </article>
            );
          })}
          {known
            .filter((i) => !view?.plans.some((p) => p.plan?.incidentId === i.incident?.incidentId))
            .map(({ corridor, incident }) => (
              <article key={incident!.incidentId}>
                <b>{kindName(incident!.kind)} without a plan</b>
                <p>
                  {names(corridor)}, at {distance(incident!.positionM)}
                </p>
                <button
                  type="button"
                  disabled={busy || draft !== undefined}
                  onClick={() => {
                    picked.current = undefined;
                    change({ ...incident!, corridor });
                  }}
                >
                  Plan it
                </button>{" "}
                <button type="button" disabled={busy} onClick={() => void act(() => api.close(incident!.incidentId))}>
                  Close it
                </button>
              </article>
            ))}
        </section>

        <section>
          <h2>Alarms</h2>
          {view?.alarms.length === 0 && <p>None.</p>}
          <ul className="alarms">
            {view?.alarms
              .slice(-20)
              .reverse()
              .map((alarm) => (
                <li key={alarm.number}>
                  <time>{new Date(Number(alarm.atMs)).toLocaleTimeString()}</time> {named(alarm.detail, called)}
                </li>
              ))}
          </ul>
        </section>
      </aside>
    </div>
  );
}

interface DraftProps {
  draft: ReportIncident;
  corridor: Corridor;
  choices: Line[];
  /** Of each corridor. */
  names: [string, string][];
  change: (draft: ReportIncident) => void;
  turn: (corridor: string) => void;
  result: Result | undefined;
  accepted: boolean;
  setAccepted: (accepted: boolean) => void;
  reason: string;
  setReason: (reason: string) => void;
  busy: boolean;
  confirm: (result: Result) => void;
  drop: () => void;
}

function Draft(props: DraftProps) {
  const { draft, corridor, choices, change, result, accepted, reason, busy } = props;
  const lanes = Array.from({ length: corridor.lanes }, (_, i) => i + 1);
  const warnings = result?.working.warnings ?? [];
  const conflicts = result?.proposal.conflicts ?? [];
  const ready =
    result !== undefined &&
    !busy &&
    result.proposal.signs.length > 0 &&
    (conflicts.length === 0 || accepted) &&
    (warnings.length === 0 || reason.trim() !== "");
  const move = (by: number) => change({ ...draft, positionM: Math.max(0, draft.positionM + by) });
  return (
    <section className="draft">
      <h2>New incident</h2>
      <fieldset>
        <legend>What</legend>
        {KINDS.map(([kind, name]: [IncidentKind, string]) => (
          <button
            key={kind}
            type="button"
            aria-pressed={draft.kind === kind}
            onClick={() => change({ ...draft, kind })}
          >
            {name}
          </button>
        ))}
      </fieldset>
      <fieldset>
        <legend>Blocked lanes, left to right as drivers see them</legend>
        {lanes.map((lane) => (
          <button
            key={lane}
            type="button"
            className="lane"
            aria-pressed={draft.blockedLanes.includes(lane)}
            onClick={() => {
              const others = draft.blockedLanes.filter((l) => l !== lane);
              const blocked = others.length < draft.blockedLanes.length ? others : [...others, lane].sort();
              change({ ...draft, blockedLanes: blocked });
            }}
          >
            {laneName(lane, corridor.lanes)}
          </button>
        ))}
      </fieldset>
      <fieldset>
        <legend>Where</legend>
        {choices.map((line) => (
          <button
            key={line.corridor}
            type="button"
            aria-pressed={line.corridor === draft.corridor}
            onClick={() => line.corridor !== draft.corridor && props.turn(line.corridor)}
          >
            {line.name}
          </button>
        ))}
        <div className="move">
          <button type="button" onClick={() => move(-100)}>
            100 m back
          </button>
          <output>{(draft.positionM / 1_000).toFixed(2)} km</output>
          <button type="button" onClick={() => move(100)}>
            100 m on
          </button>
        </div>
      </fieldset>

      {!result && <p>Calculating…</p>}
      {result && result.proposal.signs.length === 0 && <p>No sign can help here.</p>}
      {result && result.proposal.skipped.length > 0 && (
        <p>Passed over, because they do not work: {result.proposal.skipped.join(", ")}</p>
      )}
      {warnings.length > 0 && (
        <div className="warnings">
          <h3>{warnings.length === 1 ? "Warning" : `${warnings.length} warnings`}</h3>
          <ul>
            {warnings.map((warning) => (
              <li key={warning.detail}>{sentence(named(warning.detail, props.names))}</li>
            ))}
          </ul>
          <label>
            Reason to go ahead anyway
            <textarea
              rows={2}
              maxLength={500}
              value={reason}
              onChange={(event) => props.setReason(event.target.value)}
              placeholder="Everybody on duty sees it, and it is kept"
            />
          </label>
        </div>
      )}
      {conflicts.length > 0 && (
        <div className="warnings">
          <h3>Contradicts a sign in force</h3>
          <ul>
            {conflicts.map((c) => (
              <li key={`${c.kind} ${c.sign} ${c.other}`}>{conflictText(c.kind, c.sign, c.other)}</li>
            ))}
          </ul>
          <label className="accept">
            <input type="checkbox" checked={accepted} onChange={(event) => props.setAccepted(event.target.checked)} />
            Do it all the same
          </label>
        </div>
      )}
      <div className="do">
        <button type="button" className="main" disabled={!ready} onClick={() => result && props.confirm(result)}>
          {warnings.length > 0 ? "Override and set the signs" : "Set the signs"}
        </button>
        <button type="button" disabled={busy} onClick={props.drop}>
          Discard
        </button>
      </div>
    </section>
  );
}
