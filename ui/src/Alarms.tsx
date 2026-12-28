// The page from which operators work: what is wrong now, and what nobody has acknowledged (spec 044).

import { useEffect, useRef, useState } from "react";
import type { Site } from "./App";
import {
  PRIORITIES,
  PRIORITY_NAMES,
  type Priority,
  advice,
  called,
  titled,
  inOrder,
  isNew,
  onlyHappened,
  pageOf,
  placesOf,
  priorityOf,
  stands,
  where,
} from "./alarms";
import type { StandingAlarm } from "./api";
import type { Request } from "./Operations";
import { suspected } from "./detectors";
import { useAction } from "./pages";
import { Table } from "./Table";
import { lasting, named, sentence } from "./words";

/** So many keys go into one request. */
const AT_ONCE = 100;

interface Props {
  site: Site;
  onMap: (request: Request) => void;
  sound: boolean;
  setSound: (on: boolean) => void;
}

const clock = (ms: string) => new Date(Number(ms)).toLocaleString("en-AU");

export function AlarmsPage({ site, onMap, sound, setSound }: Props) {
  const [past, setPast] = useState(false);
  const [only, setOnly] = useState<Priority>();
  const [unseen, setUnseen] = useState(false);
  const [find, setFind] = useState("");
  const [open, setOpen] = useState<string>();
  const { busy, act, note } = useAction(site);
  const roads = [...site.map.values()].map((line): [string, string] => [line.corridor, line.name]);
  const words = find.trim().toLowerCase();

  const rows = inOrder(site.alarms).map((alarm) => {
    const places = placesOf(alarm, site.signs);
    return { alarm, places, at: where(places, site.names), text: named(alarm.detail, roads) };
  });
  const seen = rows.filter(
    ({ alarm, at, text }) =>
      (!only || priorityOf(alarm) === only) &&
      (!unseen || isNew(alarm)) &&
      `${titled(alarm)} ${text} ${at} ${alarm.deviceIds.join(" ")} ${alarm.planId}`.toLowerCase().includes(words),
  );
  const waiting = seen.filter(({ alarm }) => isNew(alarm)).map(({ alarm }) => alarm.key);
  const acknowledge = (keys: string[]) =>
    void act(async () => {
      for (let i = 0; i < keys.length; i += AT_ONCE) await site.api.acknowledge(keys.slice(i, i + AT_ONCE));
    });
  const show = (alarm: StandingAlarm, places: (typeof rows)[number]["places"]) =>
    onMap({
      what: "show",
      name: titled(alarm),
      places,
      detector: ["camera_sees", "camera_off", "congestion", "loops_silent"].includes(alarm.kind) ? alarm.deviceIds[0] : undefined,
      sign: alarm.deviceIds.length === 1 ? alarm.deviceIds[0] : undefined,
    });

  const tabs = (
    <>
      <button type="button" aria-pressed={!past} onClick={() => setPast(false)}>
        Current <small>{site.alarms.length}</small>
      </button>
      <button type="button" aria-pressed={past} onClick={() => setPast(true)}>
        History
      </button>
    </>
  );
  const search = (
    <input type="search" placeholder="Find" aria-label="Find" value={find} onChange={(event) => setFind(event.target.value)} />
  );
  if (past) return <History site={site} roads={roads} words={words} tabs={tabs} search={search} />;
  return (
    <div className="content">
      <div className="levels">
        {PRIORITIES.map((priority) => {
          const of = site.alarms.filter((alarm) => priorityOf(alarm) === priority);
          const fresh = of.filter(isNew).length;
          return (
            <button
              key={priority}
              type="button"
              className={`level ${priority.toLowerCase()}${fresh > 0 ? " fresh" : ""}`}
              aria-pressed={only === priority}
              onClick={() => setOnly(only === priority ? undefined : priority)}
            >
              <b>{of.length}</b>
              <span>{PRIORITY_NAMES[priority]}</span>
              <small>{fresh > 0 ? `${fresh} new` : of.length > 0 ? "all seen" : "none"}</small>
            </button>
          );
        })}
      </div>
      <div className="filters">
        {tabs}
        <label className="check">
          <input type="checkbox" checked={unseen} onChange={(event) => setUnseen(event.target.checked)} /> New only
        </label>
        <label className="check">
          <input type="checkbox" checked={sound} onChange={(event) => setSound(event.target.checked)} /> Sound
        </label>
        {search}
        <button type="button" className="main" disabled={busy || waiting.length === 0} onClick={() => acknowledge(waiting)}>
          Acknowledge {waiting.length > 0 ? `the ${waiting.length} shown` : "all shown"}
        </button>
      </div>
      {note}
      <Table
        heads={["Priority", "Since", "What", "Where", "State", ""]}
        none={rows.length === 0 ? "Nothing is wrong, and nothing waits to be acknowledged." : "No alarm is like that."}
        rows={seen.map(({ alarm, places, at, text }) => {
          const priority = priorityOf(alarm);
          const plan = site.view.plans.find((p) => p.plan?.planId === alarm.planId && alarm.planId !== "");
          const opened = open === alarm.key;
          const page = pageOf(alarm.kind);
          const suspect = stands(alarm) ? suspected(alarm) : undefined;
          const state = stands(alarm) ? "Stands" : onlyHappened(alarm) ? "Happened once" : "Over";
          const by = [PRIORITIES.indexOf(priority), site.nowMs - Number(alarm.sinceMs), titled(alarm), at, `${state} ${isNew(alarm) ? "New" : "Seen"}`];
          return { key: alarm.key, by, row: (
            <>
              <tr className={`alarm ${isNew(alarm) ? "new" : ""} ${opened ? "open" : ""}`}>
                <td>
                  <span className={`chip level ${priority.toLowerCase()}`}>{PRIORITY_NAMES[priority]}</span>
                </td>
                <td className="when" title={clock(alarm.sinceMs)}>
                  {lasting(site.nowMs - Number(alarm.sinceMs))}
                  {alarm.times > 1 && <small> {alarm.times} times</small>}
                </td>
                <td>
                  <button type="button" className="folder" aria-expanded={opened} onClick={() => setOpen(opened ? undefined : alarm.key)}>
                    <i aria-hidden="true">{opened ? "▾" : "▸"}</i> <b>{titled(alarm)}</b>
                    {alarm.deviceIds.length === 1 && <> {alarm.deviceIds[0]}</>}
                  </button>
                  <small className="told">{text}</small>
                </td>
                <td>{at || "–"}</td>
                <td>
                  {state}
                  <small className="told">{alarm.acknowledged ? `Seen by ${alarm.acknowledged.operator}` : "New"}</small>
                </td>
                <td className="actions">
                  {suspect && (
                    <button type="button" className="main" onClick={() => onMap({ what: "new", at: suspect, why: text })}>
                      Make an incident
                    </button>
                  )}
                  {plan && (
                    <button type="button" onClick={() => onMap({ what: "change", plan: alarm.planId })}>
                      Change the plan
                    </button>
                  )}
                  {page && (
                    <a className="button" href={page[0]}>
                      {page[1]}
                    </a>
                  )}
                  {places.length > 0 && (
                    <button type="button" onClick={() => show(alarm, places)}>
                      Show on the map
                    </button>
                  )}
                  {isNew(alarm) && (
                    <button type="button" disabled={busy} onClick={() => acknowledge([alarm.key])}>
                      Acknowledge
                    </button>
                  )}
                </td>
              </tr>
              {opened && (
                <tr className="detail">
                  <td colSpan={6}>
                    <div className="machine">
                      <p>
                        <b>What to do.</b> {advice(alarm.kind)}
                      </p>
                      <dl>
                        <dt>Began</dt>
                        <dd>{clock(alarm.sinceMs)}</dd>
                        {!stands(alarm) && !onlyHappened(alarm) && (
                          <>
                            <dt>Ended</dt>
                            <dd>{clock(alarm.endedMs)}</dd>
                          </>
                        )}
                        {alarm.acknowledged && (
                          <>
                            <dt>Acknowledged</dt>
                            <dd>
                              {clock(alarm.acknowledged.atMs)} by {alarm.acknowledged.operator}
                            </dd>
                          </>
                        )}
                        {alarm.planId && (
                          <>
                            <dt>Plan</dt>
                            <dd>{alarm.planId}</dd>
                          </>
                        )}
                        {alarm.deviceIds.length > 0 && (
                          <>
                            <dt>{alarm.kind.startsWith("camera_") ? "Cameras" : ["congestion", "loops_silent"].includes(alarm.kind) ? "Road loops" : "Signs"}</dt>
                            <dd>{alarm.deviceIds.join(", ")}</dd>
                          </>
                        )}
                      </dl>
                    </div>
                  </td>
                </tr>
              )}
            </>
          ) };
        })}
      />
    </div>
  );
}

interface HistoryProps {
  site: Site;
  roads: [string, string][];
  words: string;
  tabs: React.ReactNode;
  search: React.ReactNode;
}

function History({ site, roads, words, tabs, search }: HistoryProps) {
  const alarms = site.view.alarms.map((alarm) => ({ ...alarm, text: sentence(named(alarm.detail, roads)) }));
  const found = alarms.filter((a) => `${called(a.kind)} ${a.text} ${a.devices.join(" ")} ${a.planId}`.toLowerCase().includes(words)).reverse();
  return (
    <div className="content">
      <div className="filters">
        {tabs}
        {search}
        <p>What the server that answers has told since it started, the newest first.</p>
      </div>
      <Table heads={["Time", "Kind", "What happened", "Signs", "Plan"]} none="Nothing yet." rows={found.slice(0, 200).map((alarm) => ({ key: String(alarm.number), by: [Number(alarm.atMs), called(alarm.kind), alarm.text, alarm.devices[0], alarm.planId], row: (
          <tr>
            <td className="when">{clock(alarm.atMs)}</td>
            <td>
              <span className="chip">{called(alarm.kind)}</span>
            </td>
            <td>{alarm.text}</td>
            <td title={alarm.devices.join(", ")}>
              {alarm.devices.slice(0, 3).join(", ") || "–"}
              {alarm.devices.length > 3 && <small> and {alarm.devices.length - 3} more</small>}
            </td>
            <td>{alarm.planId || "–"}</td>
          </tr>
        ) }))} />
    </div>
  );
}

/** The most urgent that nobody has acknowledged, for the top of every page. */
export function News({ alarms }: { alarms: StandingAlarm[] }) {
  const urgent = inOrder(alarms).filter((alarm) => isNew(alarm) && ["CRITICAL", "HIGH"].includes(priorityOf(alarm)));
  const [first, ...more] = urgent;
  if (!first) return null;
  return (
    <a className={`news ${priorityOf(first).toLowerCase()}`} href="#/alarms">
      <b>{titled(first)}</b> <span>{first.detail}</span>
      {more.length > 0 && <small>and {more.length} more</small>}
    </a>
  );
}

/** Two short tones for each urgent alarm that nobody has acknowledged and that was not there before. */
export function useSound(alarms: StandingAlarm[] | undefined, on: boolean) {
  const known = useRef<Set<string>>(undefined);
  useEffect(() => {
    if (!alarms) return;
    const urgent = alarms.filter((alarm) => isNew(alarm) && ["CRITICAL", "HIGH"].includes(priorityOf(alarm)));
    const now = new Set(urgent.map((alarm) => `${alarm.key} ${alarm.times}`));
    const news = known.current && [...now].some((key) => !known.current?.has(key));
    known.current = now;
    if (!news || !on) return;
    const audio = new AudioContext();
    for (const [i, pitch] of [880, 660].entries()) {
      const tone = audio.createOscillator();
      const volume = audio.createGain();
      volume.gain.value = 0.15;
      tone.frequency.value = pitch;
      tone.connect(volume).connect(audio.destination);
      tone.start(audio.currentTime + i * 0.22);
      tone.stop(audio.currentTime + i * 0.22 + 0.18);
      if (i === 1) tone.onended = () => void audio.close();
    }
  }, [alarms, on]);
}
