// The map, and the plan of an incident: worked out, changed by an operator, confirmed, and changed again.

import { useEffect, useMemo, useRef, useState } from "react";
import type { Site } from "./App";
import { type Adjusted, type IncidentKind, type OutputValue, type Proposal, Refused, type Working } from "./api";
import { Face, type Shown } from "./faces";
import { type Line, type LngLat, nearest } from "./geometry";
import { Override } from "./Override";
import { type Place, RoadMap, gantryKey } from "./RoadMap";
import { Strip } from "./Strip";
import { type Sign, beside, same, usual } from "./signs";
import { ValuePicker } from "./ValuePicker";
import { KINDS, conflictText, distance, kindName, lanesBlocked, named, said, sentence, signsOf } from "./words";

interface Result {
  draft: Adjusted;
  proposal: Proposal;
  working: Working;
}

interface Props {
  site: Site;
  hidden: boolean;
  /** A plan that is to be changed. Another object asks again. */
  editing?: { plan: string };
}

/** Another click this near to the incident opens or closes a lane. Further away it moves the incident. */
const SAME_PLACE_M = 40;

export function Operations({ site, hidden, editing }: Props) {
  const { api, road, map, view, names, look, signs: known } = site;
  const [draft, setDraft] = useState<Adjusted>();
  const [result, setResult] = useState<Result>();
  const [note, setNote] = useState("");
  const [accepted, setAccepted] = useState(false);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<string>();
  const [streets, setStreets] = useState(true);
  const [whole, setWhole] = useState(0);

  const corridors = useMemo(() => new Map(road.corridors.map((c) => [c.id, c])), [road]);
  const called = [...map.values()].map((line): [string, string] => [line.corridor, line.name]);
  const devices = useMemo(() => new Map(view.devices.map((d) => [d.report?.deviceId ?? "", d])), [view]);
  const planned = useMemo(
    () => new Map(view.plans.flatMap((p) => p.plan?.signs.map((sign) => [sign.deviceId, p.plan!.planId] as const) ?? [])),
    [view],
  );

  // One request after the other, so that the last one counts, also at the platform.
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const wanted = useRef<Adjusted>(undefined);
  wanted.current = draft;
  // What a proposal depends on besides the incident.
  const failed = [...devices.values()].filter((d) => d.report?.faulty || d.silent).map((d) => d.report?.deviceId);
  const plans = view.plans.map((p) => p.plan?.planId);
  const around = JSON.stringify([failed.sort(), plans.sort(), view.status?.nodeId]);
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
          if (!current()) return;
          const gone = error instanceof Refused && error.status === 404 && draft.replaces !== "";
          if (gone) setDraft({ ...draft, replaces: "" });
          setNote(gone ? "The plan that you were changing has ended. This would be a new one." : (error as Error).message);
        }
      });
    }, 150);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [api, draft, around, again]);
  const fresh = draft && result?.draft === draft ? result : undefined;

  const change = (next: Adjusted) => {
    setNote("");
    setDraft(next);
  };
  const leave = () => {
    setDraft(undefined);
    setResult(undefined);
    setReason("");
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

  /** Goes on from the plan in force, as it was made. */
  const edit = (planId: string) =>
    act(async () => {
      const plan = view.plans.find((p) => p.plan?.planId === planId)?.plan;
      const happened = view.incidents.find((i) => i.incident?.incidentId === plan?.incidentId);
      if (!plan || !happened?.incident) throw new Error("Nobody knows any more what that plan was made for. End it instead.");
      picked.current = undefined;
      try {
        setDraft({ ...(await api.adjustments(planId)), replaces: planId });
      } catch (error) {
        if (!(error instanceof Refused && error.status === 404)) throw error;
        // Another node has made it. What differs from its calculation now was set by hand, or might have been.
        const { incidentId, kind, positionM, blockedLanes } = happened.incident;
        const incident = { incidentId, kind, positionM, blockedLanes, corridor: happened.corridor };
        const plain: Adjusted = { incident, holdM: 0, signs: [], replaces: planId };
        const proposal = await api.propose(plain);
        const now = new Map(plan.signs.map((sign) => [sign.deviceId, sign.claim?.value]));
        const would = new Map(proposal.signs.map((sign) => [sign.deviceId, sign.value]));
        const differs = [...now].filter(([id, value]) => value && !value.blank && !same(value, would.get(id)));
        const left = [...would.keys()].filter((id) => !now.has(id));
        const signs = [...differs.map(([deviceId, value]) => ({ deviceId, value })), ...left.map((deviceId) => ({ deviceId }))];
        setDraft({ ...plain, signs });
      }
      setReason("");
      setSelected(undefined);
    });
  useEffect(() => {
    if (editing) void edit(editing.plan);
  }, [editing]);

  const place = (corridor: string, positionM: number, lane?: number): Adjusted => {
    const lanes = corridors.get(corridor)?.lanes ?? 0;
    const before = draft?.incident;
    const kept = before && corridors.get(before.corridor)?.lanes === lanes;
    const blockedLanes = lane ? [lane] : kept ? before.blockedLanes : lanes === 1 ? [1] : [];
    return {
      incidentKmh: draft?.incidentKmh,
      holdM: draft?.holdM ?? 0,
      replaces: draft?.replaces ?? "",
      signs: before?.corridor === corridor ? draft!.signs : [],
      incident: {
        incidentId: before?.incidentId || `ui-${crypto.getRandomValues(new Uint32Array(2)).join("-")}`,
        kind: before?.kind ?? "INCIDENT_KIND_ACCIDENT",
        corridor,
        positionM,
        blockedLanes,
      },
    };
  };
  const picked = useRef<LngLat>(undefined);
  const pick = (point: LngLat, nearM: number, on?: Place & { lane: number }) => {
    if (on) {
      picked.current = point;
      const at = draft?.incident;
      const here = at?.corridor === on.corridor && Math.abs(at.positionM - on.positionM) <= SAME_PLACE_M;
      change(here ? { ...draft!, incident: { ...at, blockedLanes: toggled(at.blockedLanes, on.lane) } } : place(on.corridor, on.positionM, on.lane));
      return;
    }
    const found = [...map.values()].map((line) => ({ line, ...nearest(line, point) }));
    found.sort((a, b) => a.awayM - b.awayM);
    const first = found[0];
    if (!first || first.awayM > nearM) {
      setNote("That is not on the road. Click on one of its lines.");
      return;
    }
    // Moving an incident does not change its direction by accident.
    const kept = found.find((f) => f.line.corridor === draft?.incident.corridor && f.awayM < first.awayM + nearM);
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
    const id = draft?.incident.incidentId;
    const inForce = draft?.replaces !== "" || view.plans.some((p) => p.plan?.incidentId === id);
    leave();
    // The incident of a plan in force is still there.
    if (!id || inForce) return;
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
      leave();
    });
  const setSign = (deviceId: string, to: "calculated" | "out" | OutputValue) => {
    if (!draft) return;
    const others = draft.signs.filter((sign) => sign.deviceId !== deviceId);
    const added = to === "calculated" ? [] : to === "out" ? [{ deviceId }] : [{ deviceId, value: to }];
    change({ ...draft, signs: [...others, ...added] });
  };

  const proposed = useMemo(() => {
    const signs = new Map(fresh?.proposal.signs.map((s) => [s.deviceId, s.value]));
    // What only the plan before it uses goes back to its usual value.
    const before = view.plans.find((p) => fresh?.draft.replaces && p.plan?.planId === fresh.draft.replaces)?.plan;
    const others = view.plans.filter((p) => p.plan !== before).flatMap((p) => p.plan?.signs.map((s) => s.deviceId) ?? []);
    for (const { deviceId } of before?.signs ?? []) {
      if (!signs.has(deviceId) && !others.includes(deviceId)) signs.set(deviceId, usual(known.get(deviceId)));
    }
    return signs;
  }, [fresh, view, known]);
  const now = (id: string): Shown => {
    const device = devices.get(id);
    const slots = device?.report?.slots;
    return {
      value: device?.report?.output,
      dark: !device || device.silent || device.report?.faulty === true,
      by: slots?.operator || slots?.localMaintenance ? "hand" : planned.has(id) ? "plan" : undefined,
    };
  };
  const signs = (id: string): Shown => {
    const shown = now(id);
    return proposed.has(id) ? { ...shown, value: proposed.get(id), by: "proposed" } : shown;
  };

  const focus = useMemo(() => {
    if (!fresh) return undefined;
    const used = fresh.working.signs.filter((s) => fresh.proposal.signs.some((p) => p.deviceId === s.deviceId));
    const at = fresh.draft.incident;
    return { key: `${at.incidentId} ${at.corridor}`, places: [at, ...used] };
  }, [fresh]);

  const open = view.incidents.filter((i) => i.incident && i.incident.incidentId !== draft?.incident.incidentId);
  const gantry = road.corridors
    .flatMap((c) => c.gantries.map((g) => ({ corridor: c, gantry: g })))
    .find((g) => gantryKey(g.corridor.id, g.gantry) === selected);

  return (
    <div className="desk" hidden={hidden}>
      <main>
        <RoadMap
          road={road}
          map={map}
          signs={signs}
          incidents={open.map(({ corridor, incident }) => ({ ...incident!, corridor }))}
          draft={draft?.incident}
          focus={focus}
          selected={selected}
          streets={streets}
          whole={whole}
          onPick={pick}
          onSelect={setSelected}
        />
        <div className="tools">
          <label>
            <input type="checkbox" checked={streets} onChange={(event) => setStreets(event.target.checked)} /> Street map
          </label>
          {draft && (
            <button type="button" onClick={() => setWhole((n) => n + 1)}>
              Show the whole plan
            </button>
          )}
        </div>
        {fresh && (
          <Strip
            working={fresh.working}
            proposal={fresh.proposal}
            corridors={corridors}
            names={names}
            at={fresh.draft.incident}
            signs={signs}
            selected={selected}
            onSelect={setSelected}
          />
        )}
      </main>

      <aside>
        {note && (
          <p className="error" role="alert">
            {note}
          </p>
        )}
        {gantry && (
          <section className="at-gantry">
            <h3>
              {signsOf(gantry.gantry).length > 1 ? "Signs" : "Sign"} at {distance(gantry.gantry.positionM)}
              <button type="button" className="plain" aria-label="Close" onClick={() => setSelected(undefined)}>
                ×
              </button>
            </h3>
            <p>{names(gantry.corridor.id)}</p>
            {draft && (
              <p className="tip">These choices change the plan that you are working on. No sign changes until you confirm.</p>
            )}
            {signsOf(gantry.gantry).map((id) => {
              const sign = known.get(id)!;
              const other = beside(known, sign).find((other) => !same(signs(other).value, signs(id).value));
              return (
                <details key={`${id} ${draft !== undefined}`}>
                  <summary>
                    <span>{sign.kind === "lane" ? `Lane ${sign.lane}` : sign.kind === "speed" ? "Speed" : "Message"}</span>
                    <Face id={id} kind={sign.kind} shown={now(id)} />
                    {proposed.has(id) && (
                      <>
                        → <Face id={id} kind={sign.kind} shown={signs(id)} />
                      </>
                    )}
                    <small>{id}</small>
                  </summary>
                  {other && (
                    <p className="tip">
                      Beside it, {other} shows something else: {said(signs(other).value)}.
                    </p>
                  )}
                  {draft ? (
                    <InPlan sign={sign} draft={draft} calculated={proposed.get(id)} set={(to) => setSign(id, to)} />
                  ) : (
                    <Override site={site} sign={sign} />
                  )}
                </details>
              );
            })}
          </section>
        )}
        {draft ? (
          <DraftPanel
            site={site}
            draft={draft}
            choices={[...map.values()].filter(
              (line) =>
                line.corridor === draft.incident.corridor ||
                (!draft.replaces && picked.current && nearest(line, picked.current).awayM < 150),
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
            setSign={setSign}
          />
        ) : (
          <section>
            <h3>New incident</h3>
            <p>
              Click on the road where it happened. Zoom in until you see the lanes to click on the lane itself. No sign
              changes until you confirm.
            </p>
          </section>
        )}

        <section>
          <h3>In force</h3>
          {view.plans.length === 0 && <p>No plan. The signs show their usual values.</p>}
          {view.plans.map((entry) => (
            <PlanCard key={entry.plan?.planId} site={site} entry={entry}>
              {entry.plan?.planId === draft?.replaces ? (
                <p className="tip">You are changing this plan. It stays in force until you confirm.</p>
              ) : (
                <div className="do">
                  <button type="button" className="main" disabled={busy || !!draft} onClick={() => void edit(entry.plan!.planId)}>
                    Change
                  </button>
                  <button type="button" disabled={busy || !entry.plan} onClick={() => void act(() => endPlan(site, entry.plan!.planId))}>
                    End and clear the signs
                  </button>
                </div>
              )}
            </PlanCard>
          ))}
          {open
            .filter((i) => !view.plans.some((p) => p.plan?.incidentId === i.incident?.incidentId))
            .map(({ corridor, incident }) => (
              <article key={incident!.incidentId}>
                <b>{kindName(incident!.kind)} without a plan</b>
                <p>
                  {names(corridor)}, at {distance(incident!.positionM)}
                </p>
                <div className="do">
                  <button
                    type="button"
                    disabled={busy || draft !== undefined}
                    onClick={() => {
                      picked.current = undefined;
                      const { incidentId, kind, positionM, blockedLanes } = incident!;
                      change({
                        incident: { incidentId, kind, positionM, blockedLanes, corridor },
                        holdM: 0,
                        signs: [],
                        replaces: "",
                      });
                    }}
                  >
                    Plan it
                  </button>
                  <button type="button" disabled={busy} onClick={() => void act(() => api.close(incident!.incidentId))}>
                    Close it
                  </button>
                </div>
              </article>
            ))}
        </section>
      </aside>
    </div>
  );
}

const toggled = (lanes: number[], lane: number) =>
  lanes.includes(lane) ? lanes.filter((l) => l !== lane) : [...lanes, lane].sort();

/** Takes a plan off the signs, and closes its incident if no other plan is for it. */
export async function endPlan({ api, view }: Site, planId: string): Promise<void> {
  const incident = view.plans.find((p) => p.plan?.planId === planId)?.plan?.incidentId;
  await api.clear(planId);
  const other = view.plans.some((p) => p.plan?.planId !== planId && p.plan?.incidentId === incident);
  if (incident && !other && view.incidents.some((i) => i.incident?.incidentId === incident)) await api.close(incident);
}

export function progressText({ progress, missing, plan }: Site["view"]["plans"][number]): string {
  switch (progress) {
    case "PLAN_PROGRESS_APPLIED":
      return `All ${plan?.signs.length} signs follow it.`;
    case "PLAN_PROGRESS_SENDING":
      return "Sending…";
    case "PLAN_PROGRESS_PARTIAL":
      return `These signs do not follow it: ${missing.join(", ")}`;
    default:
      return "Confirmed before this node took control.";
  }
}

interface PlanCardProps {
  site: Site;
  entry: Site["view"]["plans"][number];
  children: React.ReactNode;
}

function PlanCard({ site, entry, children }: PlanCardProps) {
  const { view, road, names } = site;
  const found = view.incidents.find((i) => i.incident?.incidentId === entry.plan?.incidentId);
  const lanes = road.corridors.find((c) => c.id === found?.corridor)?.lanes ?? 0;
  return (
    <article>
      <b>
        {found?.incident
          ? `${kindName(found.incident.kind)}, ${lanesBlocked(found.incident.blockedLanes, lanes)}`
          : `Plan ${entry.plan?.planId}`}
      </b>
      {found?.incident && (
        <p>
          {names(found.corridor)}, at {distance(found.incident.positionM)}
        </p>
      )}
      <p className={entry.progress === "PLAN_PROGRESS_PARTIAL" ? "error" : ""}>{progressText(entry)}</p>
      {children}
    </article>
  );
}

interface InPlanProps {
  sign: Sign;
  draft: Adjusted;
  calculated?: OutputValue;
  set: (to: "calculated" | "out" | OutputValue) => void;
}

/** What a sign has to do in the plan. */
function InPlan({ sign, draft, calculated, set }: InPlanProps) {
  const byHand = draft.signs.find((s) => s.deviceId === sign.id);
  const out = byHand !== undefined && !byHand.value;
  return (
    <div className="override">
      <div className="picker">
        <button type="button" aria-pressed={!byHand} onClick={() => set("calculated")}>
          As calculated
        </button>
        <button type="button" aria-pressed={out} onClick={() => set("out")}>
          Leave out
        </button>
      </div>
      <ValuePicker key={byHand ? "hand" : "calculated"} sign={sign} value={out ? undefined : (byHand?.value ?? calculated)} pick={set} />
    </div>
  );
}

interface DraftProps {
  site: Site;
  draft: Adjusted;
  choices: Line[];
  /** Of each corridor. */
  names: [string, string][];
  change: (draft: Adjusted) => void;
  turn: (corridor: string) => void;
  result: Result | undefined;
  accepted: boolean;
  setAccepted: (accepted: boolean) => void;
  reason: string;
  setReason: (reason: string) => void;
  busy: boolean;
  confirm: (result: Result) => void;
  drop: () => void;
  setSign: (sign: string, to: "calculated") => void;
}

const LIMITS = [undefined, 40, 60, 80] as const;

function DraftPanel(props: DraftProps) {
  const { site, draft, choices, change, result, accepted, reason, busy } = props;
  const { incident } = draft;
  const corridor = site.road.corridors.find((c) => c.id === incident.corridor);
  const lanes = Array.from({ length: corridor?.lanes ?? 0 }, (_, i) => i + 1);
  const warnings = result?.working.warnings ?? [];
  const conflicts = result?.proposal.conflicts ?? [];
  const passing = conflicts.filter((c) => draft.replaces !== "" && c.planId === draft.replaces);
  const ready =
    result !== undefined &&
    !busy &&
    result.proposal.signs.length > 0 &&
    (conflicts.length === 0 || accepted) &&
    (warnings.length === 0 || reason.trim() !== "");
  const report = (next: Partial<Adjusted["incident"]>) => change({ ...draft, incident: { ...incident, ...next } });
  const move = (by: number) => report({ positionM: Math.max(0, incident.positionM + by) });

  // Where the limit of the incident begins, and the places with speeds before and after that.
  const withSpeeds = (corridor?.gantries ?? []).filter((g) => (g.speed || g.lanes.length > 0) && g.positionM < incident.positionM);
  const low = (result?.working.signs ?? []).filter((s) => s.corridor === incident.corridor && s.reason === "at_incident");
  const begins = low.length > 0 ? Math.min(...low.map((s) => s.positionM)) : undefined;
  const back = begins !== undefined ? withSpeeds.filter((g) => g.positionM < begins).at(-1)?.positionM : undefined;
  const on = begins !== undefined ? withSpeeds.find((g) => g.positionM > begins)?.positionM : undefined;
  const values = new Map(result?.proposal.signs.map((s) => [s.deviceId, s.value?.speedKmh]));
  const kmh = low.map((s) => values.get(s.deviceId)).find((speed) => speed !== undefined);

  const held = (result?.proposal.signs ?? []).filter(({ deviceId }) => {
    const slots = site.view.devices.find((d) => d.report?.deviceId === deviceId)?.report?.slots;
    return slots?.operator || slots?.localMaintenance;
  });

  return (
    <section className="draft">
      <h3>{draft.replaces ? `Change plan ${draft.replaces}` : "New incident"}</h3>
      <fieldset>
        <legend>What</legend>
        {KINDS.map(([kind, name]: [IncidentKind, string]) => (
          <button key={kind} type="button" aria-pressed={incident.kind === kind} onClick={() => report({ kind })}>
            {name}
          </button>
        ))}
      </fieldset>
      <fieldset>
        <legend>{lanes.length > 1 ? "Closed lanes. Lane 1 is on the left as you drive" : "Closed lane"}</legend>
        {lanes.map((lane) => (
          <button
            key={lane}
            type="button"
            className="lane"
            aria-pressed={incident.blockedLanes.includes(lane)}
            onClick={() => report({ blockedLanes: toggled(incident.blockedLanes, lane) })}
          >
            Lane {lane}
          </button>
        ))}
      </fieldset>
      <fieldset>
        <legend>Where</legend>
        {choices.map((line) => (
          <button
            key={line.corridor}
            type="button"
            aria-pressed={line.corridor === incident.corridor}
            onClick={() => line.corridor !== incident.corridor && props.turn(line.corridor)}
          >
            {line.name}
          </button>
        ))}
        <div className="move">
          <button type="button" onClick={() => move(-100)}>
            100 m back
          </button>
          <output>{(incident.positionM / 1_000).toFixed(2)} km</output>
          <button type="button" onClick={() => move(100)}>
            100 m on
          </button>
        </div>
      </fieldset>
      <fieldset>
        <legend>Speed limit at the incident</legend>
        {LIMITS.map((limit) => (
          <button
            key={limit ?? 0}
            type="button"
            aria-pressed={draft.incidentKmh === limit}
            onClick={() => change({ ...draft, incidentKmh: limit })}
          >
            {limit ?? "Automatic"}
          </button>
        ))}
        {begins !== undefined && (
          <div className="move">
            <button
              type="button"
              disabled={!result || back === undefined}
              onClick={() => change({ ...draft, holdM: incident.positionM - back! })}
            >
              Further back
            </button>
            <output>
              {kmh ?? "Limit"} from {distance(incident.positionM - begins)} before
            </output>
            <button
              type="button"
              disabled={!result || on === undefined || draft.holdM === 0}
              onClick={() => change({ ...draft, holdM: incident.positionM - on! })}
            >
              Closer
            </button>
          </div>
        )}
      </fieldset>

      {draft.signs.length > 0 && (
        <div>
          <h4>Changed by you</h4>
          <ul className="changes">
            {draft.signs.map(({ deviceId, value }) => (
              <li key={deviceId}>
                <span>
                  {deviceId}: {value ? said(value) : "left out"}
                </span>
                <button type="button" onClick={() => props.setSign(deviceId, "calculated")}>
                  Undo
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}

      {!result && <p>Calculating…</p>}
      {result && result.proposal.signs.length === 0 && <p>No sign can help here.</p>}
      {result && result.proposal.skipped.length > 0 && (
        <p>Passed over, because they do not work: {result.proposal.skipped.join(", ")}</p>
      )}
      {held.length > 0 && (
        <p className="tip">
          Set by hand, so they will not follow the plan until they are released: {held.map((s) => s.deviceId).join(", ")}
        </p>
      )}
      {warnings.length > 0 && (
        <div className="warnings">
          <h4>{warnings.length === 1 ? "Warning" : `${warnings.length} warnings`}</h4>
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
          <h4>Contradicts a sign in force</h4>
          <ul>
            {conflicts.map((c) => (
              <li key={`${c.kind} ${c.sign} ${c.other}`}>{conflictText(c.kind, c.sign, c.other)}</li>
            ))}
          </ul>
          {passing.length > 0 && (
            <p>
              {passing.length === conflicts.length ? "This is" : "Some of this is"} with the plan that you are replacing. It lasts
              only until every sign has confirmed the change.
            </p>
          )}
          <label className="accept">
            <input type="checkbox" checked={accepted} onChange={(event) => props.setAccepted(event.target.checked)} />
            Do it all the same
          </label>
        </div>
      )}
      <div className="do">
        <button type="button" className="main" disabled={!ready} onClick={() => result && props.confirm(result)}>
          {warnings.length > 0 ? "Override and set the signs" : draft.replaces ? "Put the change in force" : "Set the signs"}
        </button>
        <button type="button" disabled={busy} onClick={props.drop}>
          Discard
        </button>
      </div>
    </section>
  );
}
