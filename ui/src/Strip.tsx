// The signs that traffic passes on its way to the incident, in the order it passes them.

import type { Corridor, Proposal, WorkedSign, Working } from "./api";
import { gantryKey } from "./RoadMap";
import { Face, type Signs } from "./faces";
import { type Line, exitAfter } from "./geometry";
import { distance, normalAt, signsOf, why, worthShowing } from "./words";

interface Props {
  working: Working;
  proposal: Proposal;
  corridors: Map<string, Corridor>;
  map: Map<string, Line>;
  names: (corridor: string) => string;
  at: { corridor: string; positionM: number };
  signs: Signs;
  selected?: string;
  onSelect: (key: string) => void;
  open: boolean;
  setOpen: (open: boolean) => void;
}

export function Strip({ working, proposal, corridors, map, names, at, signs, selected, onSelect, open, setOpen }: Props) {
  const values = new Map(proposal.signs.map((sign) => [sign.deviceId, sign.value]));
  const ways = new Map<string, Map<string, WorkedSign>>([[at.corridor, new Map()]]);
  for (const sign of working.signs) {
    const way = ways.get(sign.corridor) ?? new Map<string, WorkedSign>();
    ways.set(sign.corridor, way.set(sign.deviceId, sign));
  }
  return (
    <section className={open ? "strip" : "strip folded"} aria-label="Signs before the incident">
      <button type="button" className="fold-strip" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "⌄ Hide the signs of the plan" : "⌃ Show the signs of the plan"}
      </button>
      {open && [...ways].map(([id, way]) => {
        const corridor = corridors.get(id);
        // A card for each gantry, and for each group of speed signs.
        const all = [...(corridor?.gantries ?? [])]
          .map((gantry) => ({ gantry, worked: signsOf(gantry).flatMap((sign) => way.get(sign) ?? []) }))
          .filter(({ worked }) => worked.length > 0)
          .sort((a, b) => a.gantry.positionM - b.gantry.positionM);
        const places = worthShowing(all, (sign) => values.has(sign));
        const further = all.length - places.length;
        // Nothing happens on a ramp whose signs all keep what they show.
        if (id !== at.corridor && !all.some(({ worked }) => worked.some((sign) => values.has(sign.deviceId) || sign.reason === "out_of_use"))) return null;
        return (
          <div key={id} className="way">
            <h3>
              {names(id)}{" "}
              <small>
                direction of travel →. Click on a sign to change what the plan does with it.
                {further > 0 && ` ${further} ${further === 1 ? "place" : "places"} further back not shown: the signs there keep what they show.`}
              </small>
            </h3>
            <ol>
              {places.map(({ gantry, worked }) => {
                const { positionM } = gantry;
                const key = gantryKey(id, gantry);
                const lanes = [...gantry.lanes].sort((a, b) => a.lane - b.lane);
                const has = (sign: string) => worked.some((w) => w.deviceId === sign);
                const speeds = worked.some((w) => w.deviceId !== gantry.message);
                const whys = new Set(worked.map((sign) => why(sign, values.get(sign.deviceId), corridor, exitAfter(map.get(id), sign.positionM)?.name)));
                const unused = worked.every((w) => !values.has(w.deviceId));
                return (
                  <li key={key} className={`${unused ? "unused" : ""} ${selected === key ? "selected" : ""}`}>
                    <button type="button" onClick={() => onSelect(key)}>
                      <span className="faces">
                        {lanes.some((lane) => has(lane.deviceId)) && (
                          <span className="lanes">
                            {lanes.map(({ deviceId }) => (
                              <Face key={deviceId} id={deviceId} kind="lane" shown={signs(deviceId)} />
                            ))}
                          </span>
                        )}
                        <span className="pair">
                          {gantry.speeds
                            .filter(({ deviceId }) => has(deviceId))
                            .map(({ deviceId }) => (
                              <Face key={deviceId} id={deviceId} kind="speed" shown={signs(deviceId)} />
                            ))}
                        </span>
                        {gantry.message && has(gantry.message) && (
                          <Face id={gantry.message} kind="message" shown={signs(gantry.message)} />
                        )}
                      </span>
                      <b>{distance(worked[0]!.distanceM)}</b>
                      {lanes.length === 0 && gantry.speeds.length > 0 && (
                        <small>{gantry.speeds.map(({ deviceId }) => deviceId).join(" + ")}</small>
                      )}
                      {lanes.some((lane) => has(lane.deviceId)) && <small>Lane signs</small>}
                      {speeds && corridor && (
                        <small>usual limit {normalAt(corridor, positionM)}</small>
                      )}
                      {[...whys].map((text) => (
                        <span key={text} className="why">
                          {text}
                        </span>
                      ))}
                    </button>
                  </li>
                );
              })}
              <li className="end">
                {id === at.corridor ? (
                  <span className="pin draft">!</span>
                ) : (
                  <span>
                    joins {corridor?.joins && names(corridor.joins.corridor)}
                  </span>
                )}
              </li>
            </ol>
          </div>
        );
      })}
    </section>
  );
}
