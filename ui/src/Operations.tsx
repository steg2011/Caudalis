// The map, and the plan of an incident: worked out, changed by an operator, confirmed, and changed again.

import { useEffect, useMemo, useRef, useState } from "react";
import type { Site } from "./App";
import { type Adjusted, type Gantry, type IncidentKind, type OutputValue, type PlanSigns, type Proposal, Refused, type Working } from "./api";
import type { Suspected } from "./detectors";
import { Face, Hand, type Shown, Together } from "./faces";
import { type Line, type LngLat, at as pointAt, exitAfter, goals, nearest } from "./geometry";
import { Override, Whom } from "./Override";
import { useKept, useLayers } from "./kept";
import { LAYER_NAMES, isFiltered } from "./layers";
import { type Place, RoadMap, gantryKey } from "./RoadMap";
import { Strip } from "./Strip";
import { laneAlong, lanesAt } from "./road";
import { DetectorPanel } from "./DetectorPanel";
import { type Sign, same, usual } from "./signs";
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
  /** What another page asks for. Another object asks again. */
  request?: Request;
}

/** Something that another page wants to be done or seen on the map. */
export type Request =
  | { what: "change"; plan: string }
  | { what: "end"; plan: string }
  /** An incident that a detector has told of. */
  | { what: "new"; at: Suspected; why: string }
  | { what: "show"; name: string; places: Place[]; /** The one that it is about. */ sign?: string; detector?: string };

/** What somebody looks at: a plan in force, or an incident without one. */
interface Chosen {
  plan?: string;
  incident?: string;
  /** They have asked to end it, and still have to confirm. */
  ending?: boolean;
}

/** Another click this near to the incident opens or closes a lane. Further away it moves the incident. */
const SAME_PLACE_M = 40;

export function Operations({ site, hidden, request }: Props) {
  const { api, road, map, view, names, look, signs: known } = site;
  const [draft, setDraft] = useState<Adjusted>();
  const [result, setResult] = useState<Result>();
  const [note, setNote] = useState("");
  const [accepted, setAccepted] = useState(false);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<string>();
  const [chosen, setChosen] = useState<Chosen>();
  const [shown, setShown] = useState<Extract<Request, { what: "show" }>>();
  const [panel, setPanel] = useKept("panel", true);
  const [strip, setStrip] = useKept("strip", true);
  const [streets, setStreets] = useState(true);
  const [layers, setLayers] = useLayers();
  const [whole, setWhole] = useState(0);
  /** What a detector said of the incident that is being planned. */
  const [from, setFrom] = useState("");
  const [detector, setDetector] = useState<string>();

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
  const around = JSON.stringify([failed.sort(), plans.sort(), view.status?.nodeId, road.version]);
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
    setChosen(undefined);
    setPanel(true);
  };
  const select = (gantry: string) => {
    setSelected(gantry);
    setPanel(true);
  };
  const leave = () => {
    setDraft(undefined);
    setResult(undefined);
    setReason("");
    setFrom("");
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
      setChosen(undefined);
      setPanel(true);
    });
  /** Shows a plan or an incident on the map, and asks whether to end it if somebody wants that. */
  const lookAt = (next: Chosen) => {
    setPanel(true);
    if (draft) {
      setNote("You are working on another plan. Confirm it or drop it first.");
      return;
    }
    setNote("");
    setSelected(undefined);
    setChosen(next);
    setWhole((n) => n + 1);
  };
  // Only once there is a map to see it on.
  const done = useRef<Request>(undefined);
  useEffect(() => {
    if (!request || hidden || done.current === request) return;
    done.current = request;
    setShown(undefined);
    if (request.what === "change") void edit(request.plan);
    else if (request.what === "end") lookAt({ plan: request.plan, ending: true });
    else if (request.what === "new") report(request.at, request.why);
    else {
      setShown(request);
      setDetector(request.detector);
      if (request.detector) setPanel(true);
      const [at] = request.places;
      const gantry = corridors.get(at?.corridor ?? "")?.gantries.find((g) => signsOf(g).includes(request.sign ?? ""));
      if (at && gantry) {
        setChosen(undefined);
        setSelected(gantryKey(at.corridor, gantry));
        setPanel(true);
      }
      setWhole((n) => n + 1);
    }
  }, [request, hidden]);

  const place = (corridor: string, positionM: number, lane?: number): Adjusted => {
    const lanesOf = (corridor: string, positionM: number) => {
      const on = corridors.get(corridor);
      return on ? lanesAt(on, positionM) : 0;
    };
    const lanes = lanesOf(corridor, positionM);
    const before = draft?.incident;
    const kept = before && lanesOf(before.corridor, before.positionM) === lanes;
    // A road that is closed stays closed, however many lanes it has there.
    const all = before && before.blockedLanes.length === lanesOf(before.corridor, before.positionM);
    const blockedLanes = lane ? [lane] : all ? everyLane(lanes) : kept ? before.blockedLanes : lanes === 1 ? [1] : [];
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
  /** Works out the plan for what a detector has told of. The operator can still change all of it. */
  const report = ({ corridor, positionM, kind, lanes }: Suspected, why: string) => {
    setPanel(true);
    const on = corridors.get(corridor);
    if (draft || !on) {
      setNote(draft ? "You are working on another plan. Confirm it or drop it first." : "That is not on this version of the road.");
      return;
    }
    const line = map.get(corridor);
    picked.current = line && pointAt(line, positionM).point;
    const { incident, ...rest } = place(corridor, positionM);
    const count = lanesAt(on, positionM);
    const blockedLanes = lanes.length > 0 ? lanes.filter((lane) => lane <= count) : incident.blockedLanes;
    change({ ...rest, incident: { ...incident, kind, blockedLanes } });
    setSelected(undefined);
    setDetector(undefined);
    setShown(undefined);
    setFrom(why);
    setWhole((n) => n + 1);
  };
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
  const setSigns = (ids: string[], to: "calculated" | "out" | OutputValue) => {
    if (!draft) return;
    const others = draft.signs.filter((sign) => !ids.includes(sign.deviceId));
    const added = ids.map((deviceId) => (to === "out" || to === "calculated" ? { deviceId } : { deviceId, value: to }));
    change({ ...draft, signs: [...others, ...(to === "calculated" ? [] : added)] });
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
  const looked = chosen?.plan ? view.plans.find((p) => p.plan?.planId === chosen.plan)?.plan : undefined;
  const lookedIncident = looked?.incidentId ?? chosen?.incident;
  // Somebody else may have ended it.
  const gone = chosen?.plan !== undefined && !looked;
  const now = (id: string): Shown => {
    const device = devices.get(id);
    const slots = device?.report?.slots;
    return {
      value: device?.report?.output,
      dark: !device || device.silent || device.report?.faulty === true,
      by: slots?.localMaintenance ? "cabinet" : slots?.operator ? "hand" : planned.has(id) ? "plan" : undefined,
      held: Boolean(slots?.operator),
    };
  };
  const ofLooked = new Set(looked?.signs.map((sign) => sign.deviceId));
  const signs = (id: string): Shown => {
    const shown: Shown = { ...now(id), ...(ofLooked.has(id) && { marked: chosen?.ending ? "ending" : "chosen" }) };
    return proposed.has(id) ? { ...shown, value: proposed.get(id), by: "proposed" } : shown;
  };

  const lookedSigns = looked?.signs.map((sign) => sign.deviceId).join();
  const focus = useMemo(() => {
    if (fresh) {
      const used = fresh.working.signs.filter((s) => fresh.proposal.signs.some((p) => p.deviceId === s.deviceId));
      const at = fresh.draft.incident;
      return { key: `${at.incidentId} ${at.corridor}`, places: [at, ...used] };
    }
    if (chosen) {
      const found = view.incidents.find((i) => i.incident?.incidentId === lookedIncident);
      const signs = (lookedSigns?.split(",") ?? []).flatMap((id) => known.get(id) ?? []);
      const places = signs.map((sign) => ({ corridor: sign.corridor.id, positionM: sign.positionM }));
      if (found?.incident) places.push({ corridor: found.corridor, positionM: found.incident.positionM });
      return { key: `${chosen.plan} ${lookedIncident}`, places };
    }
    return shown && { key: shown.name, places: shown.places };
    // The view changes every second, and the plan or incident does not.
  }, [fresh, chosen, lookedIncident, lookedSigns, shown, known]);

  const places = useMemo(() => goals(map.values()), [map]);
  const exits = useMemo(() => exitsOf(map, fresh?.working), [map, fresh]);
  const open = view.incidents.filter((i) => i.incident && i.incident.incidentId !== draft?.incident.incidentId);
  const held = [...known.values()].filter((sign) => devices.get(sign.id)?.report?.slots?.operator);
  const showSign = ({ id, corridor, positionM }: Sign) => {
    const stands = corridor.gantries.find((g) => signsOf(g).includes(id));
    if (stands) setSelected(gantryKey(corridor.id, stands));
    if (draft) return;
    setChosen(undefined);
    setShown({ what: "show", name: id, sign: id, places: [{ corridor: corridor.id, positionM }] });
    setWhole((n) => n + 1);
  };
  const gantry = road.corridors
    .flatMap((c) => c.gantries.map((g) => ({ corridor: c, gantry: g })))
    .find((g) => gantryKey(g.corridor.id, g.gantry) === selected);

  return (
    <div className={panel ? "desk" : "desk folded"} hidden={hidden}>
      <main>
        <RoadMap
          road={road}
          map={map}
          signs={signs}
          incidents={open.map(({ corridor, incident }) => ({ ...incident!, corridor }))}
          draft={draft?.incident}
          exits={exits}
          focus={focus}
          selected={selected}
          streets={streets}
          layers={layers}
          whole={whole}
          onPick={pick}
          onSelect={select}
          detectors={site.detectors}
          detector={detector}
          onDetector={(id) => {
            setDetector(id);
            setPanel(true);
          }}
          chosen={lookedIncident}
          onIncident={(incident) => {
            const plan = view.plans.find((p) => p.plan?.incidentId === incident)?.plan?.planId;
            lookAt({ plan, incident });
          }}
        />
        <div className="tools">
          <label>
            <input type="checkbox" checked={streets} onChange={(event) => setStreets(event.target.checked)} /> Street map
          </label>
          <details className="layers">
            <summary>
              Filter{isFiltered(layers) && <b> on</b>}
            </summary>
            {LAYER_NAMES.map(([layer, name]) => (
              <label key={layer}>
                <input type="checkbox" checked={layers[layer]} onChange={(event) => setLayers({ ...layers, [layer]: event.target.checked })} /> {name}
              </label>
            ))}
            <label className="busy">
              <input type="checkbox" checked={layers.busy} onChange={(event) => setLayers({ ...layers, busy: event.target.checked })} /> Only those in use or
              with a fault
            </label>
            <small>Incidents, the plan you look at, and signs set by an operator are always shown.</small>
          </details>
          {!draft && (
            <select
              aria-label="Go to"
              value=""
              onChange={(event) => {
                const goal = places[Number(event.target.value)]!;
                setChosen(undefined);
                setShown({ what: "show", name: goal.name === goal.road ? goal.road : `${goal.road}, ${goal.name}`, places: goal.places });
                setWhole((n) => n + 1);
              }}
            >
              <option value="" disabled>
                Go to…
              </option>
              {[...new Set(places.map((goal) => goal.road))].map((road) => (
                <optgroup key={road} label={road}>
                  {places.map((goal, i) =>
                    goal.road === road ? (
                      <option key={goal.name} value={i}>
                        {goal.name === road ? "All of it" : goal.name}
                      </option>
                    ) : null,
                  )}
                </optgroup>
              ))}
            </select>
          )}
          {(draft || looked) && (
            <button type="button" onClick={() => setWhole((n) => n + 1)}>
              Show the whole plan
            </button>
          )}
          {shown && !draft && !chosen && <span>{shown.name}</span>}
        </div>
        {fresh && (
          <Strip
            working={fresh.working}
            proposal={fresh.proposal}
            corridors={corridors}
            map={map}
            names={names}
            at={fresh.draft.incident}
            signs={signs}
            selected={selected}
            onSelect={select}
            open={strip}
            setOpen={setStrip}
          />
        )}
      </main>

      <button
        type="button"
        className="fold"
        aria-expanded={panel}
        aria-label={panel ? "Hide the side panel" : "Show the side panel"}
        title={panel ? "Hide the side panel" : "Show the side panel"}
        onClick={() => setPanel(!panel)}
      >
        {panel ? "›" : "‹"}
      </button>
      <aside hidden={!panel}>
        {note && (
          <p className="error" role="alert">
            {note}
          </p>
        )}
        {detector && (
          <DetectorPanel site={site} id={detector} busy={draft !== undefined} report={report} close={() => setDetector(undefined)} />
        )}
        {draft && from && (
          <p className="tip">
            Made of an alarm: {from}. Look at the camera, and correct the place, the lanes and the kind. No sign changes
            until you confirm.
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
            {rowsOf(gantry.gantry).map((ids) => {
              const sign = known.get(ids[0]!)!;
              return (
                <details key={`${ids.join()} ${draft !== undefined}`} open={ids.length === signsOf(gantry.gantry).length}>
                  <summary>
                    <span>{sign.kind === "lane" ? `Lane ${sign.lane}` : sign.kind === "speed" ? "Speed" : "Message"}</span>
                    {ids.length > 1 ? <Together ids={ids} signs={now} /> : <Face id={sign.id} kind={sign.kind} shown={now(sign.id)} />}
                    {ids.some((id) => now(id).held) && <Hand />}
                    {ids.some((id) => proposed.has(id)) && (
                      <>
                        →{" "}
                        {ids.length > 1 ? <Together ids={ids} signs={signs} /> : <Face id={sign.id} kind={sign.kind} shown={signs(sign.id)} />}
                      </>
                    )}
                    <small>{ids.join(" + ")}</small>
                  </summary>
                  {ids.length > 1 && (
                    <p className="tip">
                      These act together{sign.byHand ? ", as an administrator has set" : ""}.{" "}
                      {ids.some((id) => !same(signs(id).value, signs(ids[0]!).value)) && (
                        <b>They show different things: {ids.map((id) => `${id} ${said(signs(id).value)}`).join(", ")}.</b>
                      )}
                    </p>
                  )}
                  {draft ? (
                    <InPlan sign={sign} ids={ids} draft={draft} calculated={(id) => proposed.get(id)} set={setSigns} />
                  ) : (
                    <Override site={site} sign={sign} />
                  )}
                </details>
              );
            })}
          </section>
        )}
        {gone && (
          <section>
            <h3>That plan has ended</h3>
            <button type="button" onClick={() => setChosen(undefined)}>
              OK
            </button>
          </section>
        )}
        {looked && chosen?.ending && (
          <EndPanel
            site={site}
            plan={looked}
            now={now}
            busy={busy}
            end={() =>
              void act(async () => {
                await endPlan(site, looked.planId);
                setChosen(undefined);
              })
            }
            keep={() => setChosen({ plan: looked.planId })}
          />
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
            setSign={(sign, to) => setSigns([sign], to)}
          />
        ) : (
          !chosen?.ending && (
          <section>
            <h3>New incident</h3>
            <p>
              Click on the road where it happened. Zoom in until you see the lanes to click on the lane itself. No sign
              changes until you confirm.
            </p>
          </section>
          )
        )}

        {held.length > 0 && (
          <section className="held-signs">
            <h3>
              <span>
                <Hand /> Set by an operator
              </span>
              <a href="#/signs?show=hand">All details</a>
            </h3>
            <p>These go before every plan until somebody releases them.</p>
            <ul className="changes back">
              {held.map((sign) => (
                <li key={sign.id}>
                  <button type="button" className="link" onClick={() => showSign(sign)}>
                    {sign.id}
                  </button>
                  <span className="turns">
                    <Face id={sign.id} kind={sign.kind} shown={{ ...now(sign.id), by: undefined }} />
                    <button type="button" disabled={busy} onClick={() => void act(() => api.releaseSign(sign.id))}>
                      Release
                    </button>
                  </span>
                </li>
              ))}
            </ul>
          </section>
        )}
        <section>
          <h3>In force</h3>
          {view.plans.length === 0 && <p>No plan. The signs show their usual values.</p>}
          {view.plans.map((entry) => (
            <PlanCard key={entry.plan?.planId} site={site} entry={entry} chosen={entry.plan?.planId === chosen?.plan}>
              {entry.plan?.planId === draft?.replaces ? (
                <p className="tip">You are changing this plan. It stays in force until you confirm.</p>
              ) : (
                <div className="do">
                  <button type="button" className="main" disabled={busy || !!draft} onClick={() => void edit(entry.plan!.planId)}>
                    Change
                  </button>
                  <button type="button" disabled={busy || !!draft} onClick={() => lookAt({ plan: entry.plan!.planId })}>
                    Show
                  </button>
                  <button
                    type="button"
                    disabled={busy || !!draft || (chosen?.ending && entry.plan?.planId === chosen.plan)}
                    onClick={() => lookAt({ plan: entry.plan!.planId, ending: true })}
                  >
                    End…
                  </button>
                </div>
              )}
            </PlanCard>
          ))}
          {open
            .filter((i) => !view.plans.some((p) => p.plan?.incidentId === i.incident?.incidentId))
            .map(({ corridor, incident }) => (
              <article key={incident!.incidentId} className={incident!.incidentId === chosen?.incident ? "chosen" : ""}>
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

const everyLane = (count: number) => Array.from({ length: count }, (_, i) => i + 1);

/** Where a plan sends traffic off, in the direction of travel. */
function exitsOf(map: Map<string, Line>, working: Working | undefined): (Place & { name: string })[] {
  const signs = (working?.signs ?? []).filter((sign) => sign.reason === "diverts");
  const exits = signs.flatMap(({ corridor, positionM }) => {
    const exit = exitAfter(map.get(corridor), positionM);
    return exit ? [{ corridor, positionM: exit.atM, name: exit.name }] : [];
  });
  return exits.sort((a, b) => a.positionM - b.positionM);
}

/** The signs of a place in the rows of the panel: each by itself, but speed signs that act together in one. */
function rowsOf(gantry: Gantry): string[][] {
  const speeds = gantry.speeds.map((sign) => sign.deviceId);
  const others = signsOf(gantry).filter((id) => !speeds.includes(id));
  return [...(speeds.length > 0 ? [speeds] : []), ...others.map((id) => [id])];
}

interface EndProps {
  site: Site;
  plan: PlanSigns;
  now: (id: string) => Shown;
  busy: boolean;
  end: () => void;
  keep: () => void;
}

/** What ending a plan does, next to the map that shows where. */
function EndPanel({ site, plan, now, busy, end, keep }: EndProps) {
  const { view, road, names, signs } = site;
  const found = view.incidents.find((i) => i.incident?.incidentId === plan.incidentId);
  const corridor = road.corridors.find((c) => c.id === found?.corridor);
  const others = view.plans.filter((p) => p.plan?.planId !== plan.planId);
  const usedBy = (id: string) => others.find((p) => p.plan?.signs.some((sign) => sign.deviceId === id))?.plan?.planId;
  const rows = plan.signs.flatMap(({ deviceId }) => signs.get(deviceId) ?? []);
  rows.sort((a, b) => a.corridor.id.localeCompare(b.corridor.id) || a.positionM - b.positionM || (a.lane ?? 0) - (b.lane ?? 0));
  return (
    <section className="end-plan">
      <h3>End this plan?</h3>
      <p>
        <b>
          {found?.incident && corridor
            ? `${kindName(found.incident.kind)}, ${lanesBlocked(found.incident.blockedLanes, lanesAt(corridor, found.incident.positionM))}`
            : `Plan ${plan.planId}`}
        </b>
        {found?.incident && (
          <>
            <br />
            {names(found.corridor)}, at {distance(found.incident.positionM)}
          </>
        )}
      </p>
      <p>These {rows.length} signs, outlined on the map, go back:</p>
      <ul className="changes back">
        {rows.map((sign) => {
          const shown = now(sign.id);
          const other = usedBy(sign.id);
          return (
            <li key={sign.id}>
              <span>{sign.id}</span>
              <span className="turns">
                <Face id={sign.id} kind={sign.kind} shown={{ ...shown, by: undefined }} />→
                {shown.by === "hand" || shown.by === "cabinet" ? (
                  <small>stays, set by hand</small>
                ) : other ? (
                  <small>as plan {other} wants</small>
                ) : (
                  <Face id={sign.id} kind={sign.kind} shown={{ value: usual(sign), dark: shown.dark }} />
                )}
              </span>
            </li>
          );
        })}
      </ul>
      <div className="do">
        <button type="button" className="main danger" disabled={busy} onClick={end}>
          End the plan
        </button>
        <button type="button" disabled={busy} onClick={keep}>
          Keep it
        </button>
      </div>
    </section>
  );
}

interface PlanCardProps {
  site: Site;
  entry: Site["view"]["plans"][number];
  chosen: boolean;
  children: React.ReactNode;
}

function PlanCard({ site, entry, chosen, children }: PlanCardProps) {
  const { view, road, names } = site;
  const found = view.incidents.find((i) => i.incident?.incidentId === entry.plan?.incidentId);
  const corridor = road.corridors.find((c) => c.id === found?.corridor);
  const lanes = corridor && found?.incident ? lanesAt(corridor, found.incident.positionM) : 0;
  return (
    <article className={chosen ? "chosen" : ""}>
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
  /** That sign, or all that act together with it. */
  ids: string[];
  draft: Adjusted;
  calculated: (id: string) => OutputValue | undefined;
  set: (ids: string[], to: "calculated" | "out" | OutputValue) => void;
}

/** What signs have to do in the plan. */
function InPlan({ sign, ids, draft, calculated, set }: InPlanProps) {
  const [one, setOne] = useState<string>();
  const meant = one ? [one] : ids;
  const byHand = draft.signs.find((s) => s.deviceId === meant[0]);
  const out = byHand !== undefined && !byHand.value;
  return (
    <div className="override">
      <Whom group={ids} one={one} choose={setOne} />
      <div className="picker">
        <button type="button" aria-pressed={!byHand} onClick={() => set(meant, "calculated")}>
          As calculated
        </button>
        <button type="button" aria-pressed={out} onClick={() => set(meant, "out")}>
          Leave out
        </button>
      </div>
      <ValuePicker
        key={`${one} ${byHand ? "hand" : "calculated"}`}
        sign={sign}
        value={out ? undefined : (byHand?.value ?? calculated(meant[0]!))}
        pick={(value) => set(meant, value)}
      />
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
  const count = corridor ? lanesAt(corridor, incident.positionM) : 0;
  const lanes = everyLane(count);
  const closed = count > 0 && incident.blockedLanes.length === count;
  const exits = exitsOf(site.map, result?.working);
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
  const move = (by: number) => {
    const positionM = Math.max(0, incident.positionM + by);
    // Where lanes begin or end, the same strip of road has another number.
    const along = (lane: number) => (corridor ? laneAlong(corridor, lane, incident.positionM, positionM) : lane);
    const moved = [...new Set(incident.blockedLanes.map(along))].sort();
    report({ positionM, blockedLanes: closed && corridor ? everyLane(lanesAt(corridor, positionM)) : moved });
  };

  // Where the limit of the incident begins, and the places with speeds before and after that.
  const withSpeeds = (corridor?.gantries ?? []).filter((g) => (g.speeds.length > 0 || g.lanes.length > 0) && g.positionM < incident.positionM);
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
        {lanes.length > 1 && (
          <button
            type="button"
            className="lane"
            aria-pressed={closed}
            onClick={() => report({ blockedLanes: closed ? [] : lanes })}
          >
            Close the road
          </button>
        )}
      </fieldset>
      {closed && (
        <p className="closure">
          <b>Road closure.</b>{" "}
          {exits.length > 0
            ? `Message signs send traffic off at ${exits.map((exit) => exit.name).join(" and at ")}.`
            : result && "No message sign sends traffic off before it."}
        </p>
      )}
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
