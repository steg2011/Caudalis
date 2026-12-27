// The page of signs: what each is, what it shows and who wants that, and which field processor drives it.

import { useCallback, useState } from "react";
import { type Site, useEvery } from "./App";
import type { Device, Sharing, SignInfo } from "./api";
import { Face } from "./faces";
import { METRES_NEAR } from "./geometry";
import { HeldChip } from "./Held";
import type { Request } from "./Operations";
import { Override } from "./Override";
import { useAction } from "./pages";
import { type Row, Table } from "./Table";
import { BY_NAMES, HEALTH_NAMES, type Health, KIND_NAMES, type Kind, type Sign, around, health, requested } from "./signs";
import { distance, lasting, linkSize, placed, said } from "./words";

export type Show = "all" | "problems" | "hand" | "plan";

interface Props {
  site: Site;
  find: string;
  show: Show;
  onMap: (request: Request) => void;
}

const chipOf = (state: Health) => (state === "ok" ? "ok" : state === "changing" ? "wait" : "bad");

export function SignsPage({ site, find: first, show: start, onMap }: Props) {
  const { api } = site;
  const [infos, setInfos] = useState(new Map<string, SignInfo>());
  const [loads, setLoads] = useState<Sharing["fields"]>([]);
  useEvery(
    useCallback(async () => {
      try {
        const [{ signs }, sharing] = await Promise.all([api.signs(), api.sharing()]);
        setInfos(new Map(signs.map((sign) => [sign.deviceId, sign])));
        setLoads(sharing.fields);
      } catch {
        // The heading says that there is no connection.
      }
    }, [api]),
  );
  const fields = site.cabinets.map((c) => c.fieldProcessorId).sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  // A link from a field processor means that one, and fp1 is not fp10.
  const [field, setField] = useState(fields.includes(first) ? first : "");
  const [find, setFind] = useState(fields.includes(first) ? "" : first);
  const [kind, setKind] = useState<Kind | "">("");
  const [show, setShow] = useState<Show>(start);
  const [open, setOpen] = useState<string>();
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const devices = new Map(site.view.devices.map((d) => [d.report?.deviceId ?? "", d]));
  const cabinetOf = new Map(site.cabinets.flatMap((c) => c.devices.map((id) => [id, c.fieldProcessorId])));
  const rows = [...site.signs.values()].map((sign) => {
    const device = devices.get(sign.id);
    const info = infos.get(sign.id);
    const cabinet = info ? info.fieldProcessorId : (cabinetOf.get(sign.id) ?? "");
    return { sign, device, info, cabinet, wants: requested(device, sign), state: health(device, sign) };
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
      (field === "" || row.cabinet === field) &&
      [row.sign.id, row.cabinet, site.names(row.sign.corridor.id), row.info?.link?.protocol, row.info?.link?.address].join(" ").toLowerCase().includes(words),
  );
  const tab = (id: Show, name: string) => (
    <button key={id} type="button" aria-pressed={show === id} onClick={() => setShow(id)}>
      {name} <small>{rows.filter(shows[id]).length}</small>
    </button>
  );
  const heads = ["Sign", "Type", "Place", "Acts together with", "Field processor", "Requested", "By", "Shows now", "State", ""];
  const movable = seen.filter((row) => row.info?.shared).map((row) => row.sign.id);
  const choose = (id: string, on: boolean) => {
    const next = new Set(chosen);
    if (on) next.add(id);
    else next.delete(id);
    setChosen(next);
  };
  return (
    <div className="content">
      <p className="lead">
        Select a sign to see its details, to set it by hand, or to say which signs it acts together with. Tick signs to move them to
        another field processor. A click on a heading sorts the table.
      </p>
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
        <select aria-label="Field processor" value={field} onChange={(event) => setField(event.target.value)}>
          <option value="">Every field processor</option>
          {fields.map((id) => (
            <option key={id}>{id}</option>
          ))}
        </select>
        <input
          type="search"
          placeholder="Find a sign, road or address"
          aria-label="Find"
          value={find}
          onChange={(event) => setFind(event.target.value)}
        />
      </div>
      {chosen.size > 0 && (
        <section className="card chosen-signs">
          <h3>
            {chosen.size} {chosen.size === 1 ? "sign" : "signs"} selected
            <span className="do">
              <button type="button" onClick={() => setChosen(new Set([...chosen, ...movable]))}>
                Select all {movable.length} below that can move
              </button>
              <button type="button" onClick={() => setChosen(new Set())}>
                Select none
              </button>
            </span>
          </h3>
          <Mover site={site} ids={[...chosen]} fields={fields} loads={loads} moved={() => setChosen(new Set())} />
        </section>
      )}
      <Table
        heads={heads}
        none="No sign is like that."
        rows={seen.map(({ sign, device, info, cabinet, wants, state }): Row => {
          const isOpen = open === sign.id;
          const held = Boolean(device?.report?.slots?.operator);
          const others = sign.group.filter((id) => id !== sign.id);
          const by = [
            sign.id,
            `${KIND_NAMES[sign.kind]} ${sign.lane ?? ""}`,
            `${site.names(sign.corridor.id)} ${sign.positionM}`,
            others.join(", "),
            cabinet,
            wants.value?.speedKmh ?? said(wants.value),
            BY_NAMES[wants.by],
            device?.report?.output?.speedKmh ?? said(device?.report?.output),
            HEALTH_NAMES[state],
          ];
          const row = (
            <>
              <tr className={`${isOpen ? "open" : ""} ${held ? "held" : ""}`}>
                <td className="when">
                  <input
                    type="checkbox"
                    aria-label={`Select ${sign.id}`}
                    disabled={!info?.shared}
                    title={info && !info.shared ? "It is wired to its field processor, so it cannot move" : undefined}
                    checked={chosen.has(sign.id)}
                    onChange={(event) => choose(sign.id, event.target.checked)}
                  />
                  <button type="button" className="folder" aria-expanded={isOpen} onClick={() => setOpen(isOpen ? undefined : sign.id)}>
                    <i aria-hidden="true">{isOpen ? "▾" : "▸"}</i> <b>{sign.id}</b>
                  </button>
                </td>
                <td className="when">
                  {KIND_NAMES[sign.kind]}
                  {sign.lane && <small> lane {sign.lane}</small>}
                  {info?.link && <small className="told">{info.link.protocol}{info.shared ? "" : ", serial"}</small>}
                </td>
                <td className="place">
                  {distance(sign.positionM)} <small>{site.names(sign.corridor.id)}</small>
                </td>
                <td>
                  {others.join(", ") || "–"}
                  {sign.byHand && <small> set by hand</small>}
                </td>
                <td>
                  {cabinet || <span className="chip bad">None</span>}
                  {info?.moving ? (
                    <small className="told">moving to {info.preferred}</small>
                  ) : (
                    info && cabinet !== info.preferred && <small className="told">instead of {info.preferred}</small>
                  )}
                </td>
                <td>{said(wants.value)}</td>
                <td>{wants.by === "operator" ? <HeldChip /> : <span className={`chip ${wants.by}`}>{BY_NAMES[wants.by]}</span>}</td>
                <td>
                  <Face
                    id={sign.id}
                    kind={sign.kind}
                    shown={{ value: device?.report?.output, dark: state === "fault" || state === "silent" }}
                  />
                </td>
                <td>
                  <span className={`chip ${chipOf(state)}`} title={device?.report?.refusal?.reason}>
                    {HEALTH_NAMES[state]}
                  </span>
                </td>
                <td className="actions">
                  {held && <Release site={site} id={sign.id} />}
                  <button
                    type="button"
                    onClick={() => onMap({ what: "show", name: sign.id, sign: sign.id, places: [{ corridor: sign.corridor.id, positionM: sign.positionM }] })}
                  >
                    Show on the map
                  </button>
                </td>
              </tr>
              {isOpen && (
                <tr className="detail">
                  <td colSpan={heads.length}>
                    <Details site={site} sign={sign} device={device} info={info} infos={infos} state={state} fields={fields} loads={loads} />
                  </td>
                </tr>
              )}
            </>
          );
          return { key: sign.id, by, row };
        })}
      />
    </div>
  );
}

function Release({ site, id }: { site: Site; id: string }) {
  const { busy, act, note } = useAction(site);
  return (
    <>
      {note}
      <button type="button" disabled={busy} onClick={() => void act(() => site.api.releaseSign(id))}>
        Release
      </button>
    </>
  );
}

interface MoverProps {
  site: Site;
  ids: string[];
  fields: string[];
  loads: Sharing["fields"];
  moved?: () => void;
}

/** No field processor is called that. */
const OWN = "*";

/** Has an administrator say where signs belong from now on. */
function Mover({ site, ids, fields, loads, moved }: MoverProps) {
  const [to, setTo] = useState("");
  const { busy, act, note } = useAction(site);
  const target = to === OWN ? "" : to;
  const room = (field: string) => {
    const load = loads.find((one) => one.fieldProcessorId === field);
    return load ? `${field}, ${load.devices} of ${load.most} signs` : field;
  };
  return (
    <div className="override">
      <div className="do">
        <select aria-label="Move to" value={to} onChange={(event) => setTo(event.target.value)}>
          <option value="" disabled>
            Choose a field processor
          </option>
          <option value={OWN}>Back to the one of the installation</option>
          {fields.map((field) => (
            <option key={field} value={field}>
              {room(field)}
            </option>
          ))}
        </select>
        <button
          type="button"
          className="main"
          disabled={busy || to === ""}
          onClick={() =>
            void act(async () => {
              const answer = await site.api.placeSigns(ids, target);
              if (answer.refused.length === 0) moved?.();
              return placed(answer);
            })
          }
        >
          {ids.length === 1 ? "Move" : `Move ${ids.length} signs`}
        </button>
      </div>
      <p>
        Signs keep what they show while they move, and cannot be changed for a few seconds. Those on the same controller move
        together. They belong to the field processor that
        you choose from then on, and return to it after a failure. Only an administrator can move signs.
      </p>
      {note}
    </div>
  );
}

interface DetailsProps {
  site: Site;
  sign: Sign;
  device?: Device;
  info?: SignInfo;
  infos: Map<string, SignInfo>;
  state: Health;
  fields: string[];
  loads: Sharing["fields"];
}

function Details({ site, sign, device, info, infos, state, fields, loads }: DetailsProps) {
  const link = info?.link;
  const wants = requested(device, sign);
  const same = [...infos.values()].filter((other) => link?.controller && other.link?.controller === link.controller && other.shared === info?.shared);
  const others = same.map((other) => other.deviceId).filter((id) => id !== sign.id);
  const cabinet = (field: string) => (field ? <a href="#/cabinets">{field}</a> : "None");
  return (
    <div className="machine">
      <div className="about">
        <dl>
          <dt>Type</dt>
          <dd>
            {KIND_NAMES[sign.kind]}
            {sign.lane && `, over lane ${sign.lane}`}
          </dd>
          <dt>Size</dt>
          <dd>{(link && linkSize(link)) || "Not known"}</dd>
          <dt>Protocol</dt>
          <dd>
            {link?.protocol || "Not known"} {link?.driver && <small>driver {link.driver}</small>}
          </dd>
          <dt>Connection</dt>
          <dd>{!info ? "Not known" : info.shared ? "Network (IP)" : "Serial, wired to its field processor"}</dd>
          <dt>Address</dt>
          <dd>{link?.address || "Not known"}</dd>
          {others.length > 0 && (
            <>
              <dt>Same controller</dt>
              <dd>{others.join(", ")}</dd>
            </>
          )}
        </dl>
        <dl>
          <dt>Place</dt>
          <dd>
            {distance(sign.positionM)}, {site.names(sign.corridor.id)}
          </dd>
          {sign.kind !== "message" && (
            <>
              <dt>Usual limit</dt>
              <dd>{sign.normalKmh} km/h</dd>
            </>
          )}
          <dt>Controller</dt>
          <dd>
            <span className={!link ? "chip" : link.answers ? "chip ok" : "chip bad"}>{!link ? "Not known" : link.answers ? "Answers" : "Does not answer"}</span>
          </dd>
          <dt>State</dt>
          <dd>
            <span className={`chip ${chipOf(state)}`}>{HEALTH_NAMES[state]}</span> {device?.report?.refusal?.reason}
          </dd>
          <dt>Last heard</dt>
          <dd>{info?.heardMsAgo === undefined || info.heardMsAgo === null ? "Never" : lasting(Number(info.heardMsAgo))}</dd>
        </dl>
        <dl>
          <dt>Requested</dt>
          <dd>
            {said(wants.value)} <small>{BY_NAMES[wants.by]}</small>
          </dd>
          <dt>Shows now</dt>
          <dd>{said(device?.report?.output)}</dd>
          <dt>Driven by</dt>
          <dd>{info ? cabinet(info.fieldProcessorId) : "Not known"}</dd>
          <dt>Belongs to</dt>
          <dd>
            {info ? cabinet(info.preferred) : "Not known"}{" "}
            {info && info.preferred !== info.installed && <small>chosen by an administrator, installed at {info.installed}</small>}
          </dd>
        </dl>
      </div>
      <div>
        <h4>Move to another field processor</h4>
        {info?.shared ? (
          <Mover key={info.preferred} site={site} ids={[sign.id]} fields={fields} loads={loads} />
        ) : (
          <p className="tip">
            {info ? `It is wired to ${info.installed}, so no other field processor can reach it.` : "Not known yet."}
          </p>
        )}
      </div>
      <div>
        <h4>Set by hand</h4>
        <Override site={site} sign={sign} />
      </div>
      {sign.kind === "speed" && (
        <div>
          <h4>Acts together with</h4>
          <GroupEditor key={sign.group.join()} site={site} sign={sign} />
        </div>
      )}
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
