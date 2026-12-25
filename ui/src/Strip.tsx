// The signs that traffic passes on its way to the incident, in the order it passes them.

import type { Corridor, Proposal, WorkedSign, Working } from "./api";
import { Face, type Signs } from "./faces";
import { distance, normalAt, why } from "./words";

interface Props {
  working: Working;
  proposal: Proposal;
  corridors: Map<string, Corridor>;
  names: (corridor: string) => string;
  at: { corridor: string; positionM: number };
  signs: Signs;
  selected?: string;
  onSelect: (corridor: string, positionM: number) => void;
}

export function Strip({ working, proposal, corridors, names, at, signs, selected, onSelect }: Props) {
  const values = new Map(proposal.signs.map((sign) => [sign.deviceId, sign.value]));
  const ways = new Map<string, Map<number, WorkedSign[]>>([[at.corridor, new Map()]]);
  for (const sign of working.signs) {
    const way = ways.get(sign.corridor) ?? new Map<number, WorkedSign[]>();
    ways.set(sign.corridor, way);
    way.set(sign.positionM, [...(way.get(sign.positionM) ?? []), sign]);
  }
  return (
    <section className="strip" aria-label="Signs before the incident">
      {[...ways].map(([id, way]) => {
        const corridor = corridors.get(id);
        const places = [...way].sort(([a], [b]) => a - b);
        return (
          <div key={id} className="way">
            <h3>
              {names(id)} <small>direction of travel →. Click on a sign to change what the plan does with it.</small>
            </h3>
            <ol>
              {places.map(([positionM, worked]) => {
                const gantry = corridor?.gantries.find((g) => g.positionM === positionM);
                const lanes = [...(gantry?.lanes ?? [])].sort((a, b) => a.lane - b.lane);
                const has = (sign: string) => worked.some((w) => w.deviceId === sign);
                const speeds = worked.some((w) => w.deviceId !== gantry?.message);
                const whys = new Set(worked.map((sign) => why(sign, values.get(sign.deviceId), corridor)));
                const unused = worked.every((w) => !values.has(w.deviceId));
                return (
                  <li key={positionM} className={`${unused ? "unused" : ""} ${selected === `${id}@${positionM}` ? "selected" : ""}`}>
                    <button type="button" onClick={() => onSelect(id, positionM)}>
                      <span className="faces">
                        {lanes.some((lane) => has(lane.deviceId)) && (
                          <span className="lanes">
                            {lanes.map(({ deviceId }) => (
                              <Face key={deviceId} id={deviceId} kind="lane" shown={signs(deviceId)} />
                            ))}
                          </span>
                        )}
                        {gantry?.speed && has(gantry.speed) && (
                          <Face id={gantry.speed} kind="speed" shown={signs(gantry.speed)} />
                        )}
                        {gantry?.message && has(gantry.message) && (
                          <Face id={gantry.message} kind="message" shown={signs(gantry.message)} />
                        )}
                      </span>
                      <b>{distance(worked[0]!.distanceM)}</b>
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
