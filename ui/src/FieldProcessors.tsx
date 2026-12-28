// The page on which field processors are watched and managed (spec 041).

import { useCallback, useState } from "react";
import { type Site, useEvery } from "./App";
import type { Cabinet, FieldOrder, FieldOrderState, Machine, MachineService, Sharing } from "./api";
import { HeldChip } from "./Held";
import { useAction } from "./pages";
import { type Row, Table } from "./Table";
import { type Sign, health } from "./signs";
import { distance, lasting, percent, size, span } from "./words";

const HIGH = 0.85;

function Bar({ share }: { share: number }) {
  return (
    <div className={share >= HIGH ? "bar high" : "bar"} aria-hidden="true">
      <i style={{ width: `${Math.min(100, share * 100)}%` }} />
    </div>
  );
}

/** How much of the memory is used, from 0 to 1. */
function memoryUsed({ report }: Machine): number | undefined {
  if (!report.memoryBytes || report.memoryAvailableBytes === undefined) return undefined;
  return 1 - Number(report.memoryAvailableBytes) / Number(report.memoryBytes);
}

const STATES: Record<string, [string, string]> = {
  SERVICE_STATE_RUNNING: ["Running", "chip ok"],
  SERVICE_STATE_STOPPED: ["Stopped", "chip"],
  SERVICE_STATE_CHANGING: ["Starting", "chip wait"],
  SERVICE_STATE_FAILED: ["Failed", "chip bad"],
};

const ANSWERS: Record<FieldOrderState["state"], [string, string]> = {
  waiting: ["Waiting", "chip wait"],
  done: ["Done", "chip ok"],
  refused: ["Refused", "chip bad"],
  unanswered: ["No answer", "chip bad"],
};

/** Something that is asked about first. */
interface Question {
  title: string;
  means: string;
  yes: string;
  order: FieldOrder;
}

function restart(service: MachineService, field: string): Question {
  const about: Record<string, string> = {
    agent: "Its signs keep what they show. Nobody can change them for a few seconds.",
    "cabinet-bus": "The drivers connect again by themselves. The signs keep what they show meanwhile.",
    loops: "No sign depends on it. The road loops measure nothing for some seconds.",
  };
  const drives = "The signs that it drives keep what they show, and cannot be changed for a few seconds.";
  return {
    title: `Restart ${service.name} on ${field}?`,
    means: about[service.name] ?? (service.deviceIds.length > 0 ? drives : "No sign depends on it."),
    yes: "Restart",
    order: { restartService: service.name },
  };
}

function Services({ machine, site, busy, ask, give }: {
  machine: Machine;
  site: Site;
  busy: boolean;
  ask: (question: Question) => void;
  give: (order: FieldOrder) => void;
}) {
  const field = machine.report.fieldProcessorId;
  const rows = (services: MachineService[]) =>
    services.map((service): Row => {
      const [state, chip] = (service.enabled ? STATES[service.state] : ["Off", "chip"]) ?? ["Not known", "chip"];
      const needed = service.deviceIds.length;
      const loops = needed > 0 && service.deviceIds.every((id) => site.detectors.loops.some((one) => one.stationId === id));
      const what = loops ? "station" : "sign";
      const off = busy || machine.silent;
      const on = service.enabled;
      const by = [service.title, state, on && service.sinceMs ? Number(service.sinceMs) : undefined, on ? service.loadPermille : undefined, on && service.memoryBytes ? Number(service.memoryBytes) : undefined, needed];
      return { key: service.name, by, row: (
        <tr>
          <td>
            <b>{service.title}</b> <small>{service.name}</small>
          </td>
          <td>
            <span className={chip}>{state}</span>
          </td>
          <td>{service.enabled && service.sinceMs ? span(Number(service.sinceMs)) : "–"}</td>
          <td>{service.enabled && service.loadPermille !== undefined ? percent(service.loadPermille) : "–"}</td>
          <td>{service.enabled && service.memoryBytes ? size(service.memoryBytes) : "–"}</td>
          <td title={service.deviceIds.join(", ")}>
            {!service.feature ? "Always on" : needed > 0 ? `${needed} ${what}${needed > 1 ? "s" : ""}` : <small>Not needed here</small>}
          </td>
          <td className="actions">
            {service.feature && (
              <button
                type="button"
                disabled={off || (service.enabled && needed > 0)}
                title={service.enabled && needed > 0 ? `Its ${what}s need it` : undefined}
                onClick={() => give({ switchFeature: { name: service.name, on: !service.enabled } })}
              >
                {service.enabled ? "Switch off" : "Switch on"}
              </button>
            )}
            <button type="button" disabled={off || !service.enabled} onClick={() => ask(restart(service, field))}>
              Restart
            </button>
          </td>
        </tr>
      ) };
    });
  const heads = (first: string) => [first, "State", "For", "CPU", "Memory", "Used by", ""];
  const { services } = machine.report;
  return (
    <>
      <div>
        <h4>Features</h4>
        <Table heads={heads("Feature")} none="It has none." rows={rows(services.filter((s) => s.feature))} />
      </div>
      <div>
        <h4>Services</h4>
        <Table heads={heads("Service")} none="It has none." rows={rows(services.filter((s) => !s.feature))} />
      </div>
    </>
  );
}

/** What it can take from others, and what others can take from it. Nothing if none of its signs is on the network. */
function Failover({ field, sharing }: { field: string; sharing: Sharing }) {
  const load = sharing.fields.find((f) => f.fieldProcessorId === field);
  const own = sharing.devices.filter((d) => d.home === field);
  const guests = sharing.devices.filter((d) => d.holder === field && d.home !== field);
  const away = own.filter((d) => d.holder && d.holder !== field);
  const nowhere = own.filter((d) => !d.holder);
  if (!load && own.length === 0) return null;
  const signs = (count: number) => (count === 1 ? "1 sign" : `${count} signs`);
  const named = (list: Sharing["devices"], other: (device: Sharing["devices"][number]) => string) => {
    const fields = new Map<string, string[]>();
    for (const device of list) fields.set(other(device), [...(fields.get(other(device)) ?? []), device.deviceId]);
    return [...fields].map(([name, ids]) => (
      <div key={name}>
        <b>{name}</b>: {ids.join(", ")}
      </div>
    ));
  };
  const room = load?.roomElsewhere ?? 0;
  return (
    <div>
      <h4>Failover</h4>
      <dl>
        {load && (
          <>
            <dt>Load</dt>
            <dd>
              {signs(load.devices)} of at most {load.most}
              {load.devices > load.most && <span className="chip bad">More than it should have</span>}
              <Bar share={load.devices / load.most} />
            </dd>
          </>
        )}
        {away.length === 0 && (
          <>
            <dt>If it fails</dt>
            <dd>
              {own.length === 0
                ? "All its signs are wired to it, so nothing else can drive them."
                : load && room < own.length
                  ? `The others have room for ${room} of its ${signs(own.length)} on the network.`
                  : `Others take over its ${signs(own.length)} on the network after about 90 seconds.`}
              {load && own.length > 0 && room < own.length && <span className="chip bad">Not enough room</span>}
            </dd>
          </>
        )}
        {away.length > 0 && (
          <>
            <dt>Moved away</dt>
            <dd>{named(away, (d) => d.holder)}</dd>
          </>
        )}
        {nowhere.length > 0 && (
          <>
            <dt>Driven by none</dt>
            <dd>
              {nowhere.map((d) => d.deviceId).join(", ")} <small>They keep what they show.</small>
            </dd>
          </>
        )}
        {guests.length > 0 && (
          <>
            <dt>Taken over</dt>
            <dd>{named(guests, (d) => `From ${d.home}`)}</dd>
          </>
        )}
      </dl>
    </div>
  );
}

function Details({ site, cabinet, machine, signs, held, sharing }: {
  site: Site;
  cabinet: Cabinet;
  machine?: Machine;
  signs: Sign[];
  held: Sign[];
  sharing: Sharing;
}) {
  const { busy, act, note } = useAction(site);
  const [question, setQuestion] = useState<Question>();
  const field = cabinet.fieldProcessorId;
  const give = (order: FieldOrder) => {
    setQuestion(undefined);
    void act(() => site.api.orderField(field, order));
  };
  const report = machine?.report;
  const used = machine && memoryUsed(machine);
  const free = report?.memoryAvailableBytes;
  const storage = report?.storageBytes && report.storageFreeBytes;
  const count = signs.length;
  return (
    <div className="machine">
      {!machine || !report ? (
        <p className="tip">Nothing is known of this machine: its manager has not been heard since this server started.</p>
      ) : (
        <>
          {machine.silent && (
            <p className="error">
              Its manager was last heard {lasting(Number(machine.heardMsAgo))}. What follows is from then.
            </p>
          )}
          <div className="about">
            <div>
              <div className="meter">
                <span>
                  <span>CPU</span>
                  <b>{report.loadPermille === undefined ? "–" : percent(report.loadPermille)}</b>
                </span>
                <Bar share={(report.loadPermille ?? 0) / 1_000} />
                <small>{report.processors > 0 && `${report.processors} processors, ${report.architecture}`}</small>
              </div>
              <div className="meter">
                <span>
                  <span>Memory</span>
                  <b>{used === undefined ? "–" : `${percent(used * 1_000)} used`}</b>
                </span>
                <Bar share={used ?? 0} />
                <small>
                  {free !== undefined &&
                    report.memoryBytes &&
                    `${size(Number(report.memoryBytes) - Number(free))} used, ${size(free)} free of ${size(report.memoryBytes)}`}
                </small>
              </div>
            </div>
            <dl>
              <dt>Device type</dt>
              <dd>{report.model || "Not known"}</dd>
              <dt>IP address</dt>
              <dd>
                {report.addresses.length === 0 && "Not known"}
                {report.addresses.map(({ interface: name, address }) => (
                  <div key={`${name} ${address}`}>
                    {address} <small>{name}</small>
                  </div>
                ))}
              </dd>
              <dt>System</dt>
              <dd>
                {report.system || "Not known"} <small>{report.kernel}</small>
              </dd>
              <dt>Release</dt>
              <dd>{report.release}</dd>
            </dl>
            <dl>
              <dt>On for</dt>
              <dd>{report.upMs ? span(Number(report.upMs)) : "–"}</dd>
              <dt>Temperature</dt>
              <dd>{report.temperatureC === undefined ? "No sensor" : `${report.temperatureC} °C`}</dd>
              <dt>Storage</dt>
              <dd>
                {storage ? `${size(storage)} free of ${size(report.storageBytes!)}` : "–"}
                {cabinet.unsaved && <span className="chip bad">Cannot save</span>}
              </dd>
              <dt>Signs</dt>
              <dd>
                <a href={`#/signs?find=${encodeURIComponent(field)}`}>{count}</a>
              </dd>
            </dl>
          </div>
          <Services site={site} machine={machine} busy={busy} ask={setQuestion} give={give} />
        </>
      )}
      <Failover field={field} sharing={sharing} />
      {question && (
        <div className="ask" role="alertdialog" aria-label={question.title}>
          <b>{question.title}</b>
          <p>{question.means}</p>
          <div className="do">
            <button type="button" className="main" autoFocus disabled={busy} onClick={() => give(question.order)}>
              {question.yes}
            </button>
            <button type="button" onClick={() => setQuestion(undefined)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      <div className="do">
        <button
          type="button"
          disabled={busy || !machine || machine.silent}
          onClick={() =>
            setQuestion({
              title: `Restart ${field}?`,
              means: `Its ${count === 1 ? "sign keeps" : `${count} signs keep`} what they show. Nobody can change them until it is back, which takes a minute or so.`,
              yes: "Restart the field processor",
              order: { restartMachine: true },
            })
          }
        >
          Restart the field processor
        </button>
        <a className="button" href={`#/signs?find=${encodeURIComponent(field)}`}>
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
      </div>
      {note}
      {machine && machine.orders.length > 0 && (
        <div>
          <h4>Last orders</h4>
          <Table heads={["Order", "By", "When", "Result"]} none="" rows={machine.orders.map((order) => {
              const [text, chip] = ANSWERS[order.state];
              return { key: order.orderId, by: [order.what, order.operator, Number(order.givenMsAgo), text], row: (
                <tr>
                  <td>{order.what}</td>
                  <td>{order.operator}</td>
                  <td>{lasting(Number(order.givenMsAgo))}</td>
                  <td>
                    <span className={chip}>{text}</span> {order.problem}
                  </td>
                </tr>
              ) };
            })} />
        </div>
      )}
    </div>
  );
}

export function CabinetsPage({ site }: { site: Site }) {
  const { api } = site;
  const [machines, setMachines] = useState(new Map<string, Machine>());
  const [open, setOpen] = useState<string>();
  const [sharing, setSharing] = useState<Sharing>({ fields: [], devices: [] });
  useEvery(
    useCallback(async () => {
      try {
        const [{ machines: known }, shared] = await Promise.all([api.machines(), api.sharing()]);
        setSharing(shared);
        setMachines(new Map(known.map((machine) => [machine.report.fieldProcessorId, machine])));
      } catch {
        // The heading says that there is no connection.
      }
    }, [api]),
  );
  const devices = new Map(site.view.devices.map((d) => [d.report?.deviceId ?? "", d]));
  const loads = new Map(sharing.fields.map((load) => [load.fieldProcessorId, load]));
  const simulated = [...machines.values()].some((machine) => machine.report.simulated);
  // fp2 before fp10.
  const cabinets = [...site.cabinets].sort((a, b) => a.fieldProcessorId.localeCompare(b.fieldProcessorId, "en", { numeric: true }));
  const heads = ["Field processor", "IP address", "Where", "CPU", "Memory", "Signs", "Not working", "Last heard", "State"];
  return (
    <div className="content">
      <p className="lead">
        A field processor stands at the road, drives the signs near it, and keeps them right when it loses every site. Select one to
        see its details, restart it, or switch features on where they are needed. Signs on the network go to another one if theirs
        fails, and an administrator can move them on the page of signs.
        {simulated && " This is a demonstration: the CPU, memory and addresses are simulated."}
      </p>
      <Table heads={heads} none="None has been heard since this server started." rows={cabinets.map((cabinet) => {
          const field = cabinet.fieldProcessorId;
          const machine = machines.get(field);
          const signs = cabinet.devices.flatMap((id) => site.signs.get(id) ?? []);
          const most = loads.get(field)?.most;
          const away = sharing.devices.filter((d) => d.home === field && d.holder && d.holder !== field).length;
          const guests = sharing.devices.filter((d) => d.home !== field && d.holder === field).length;
          const bad = signs.filter((s) => ["fault", "refuses"].includes(health(devices.get(s.id), s)));
          const held = signs.filter((s) => devices.get(s.id)?.report?.slots?.operator);
          const at = signs.map((s) => s.positionM);
          const roads = [...new Set(signs.map((s) => site.names(s.corridor.id)))];
          const used = machine && memoryUsed(machine);
          const load = machine?.report.loadPermille;
          const failed = machine?.report.services.some((s) => s.enabled && s.state === "SERVICE_STATE_FAILED");
          const [state, chip] = cabinet.silent
            ? ["Not heard", "chip bad"]
            : cabinet.unsaved
              ? ["Cannot save", "chip bad"]
              : failed
                ? ["Service failed", "chip bad"]
                : ["Online", "chip ok"];
          const isOpen = open === field;
          const address = machine?.report.addresses[0]?.address.split("/")[0];
          const by = [field, address, roads[0] && `${roads[0]} ${Math.min(...at)}`, load, used, cabinet.devices.length, bad.length, Number(cabinet.heardMsAgo), state];
          return { key: field, by, row: (
            <>
              <tr className={isOpen ? "open" : undefined}>
                <td>
                  <button type="button" className="folder" aria-expanded={isOpen} onClick={() => setOpen(isOpen ? undefined : field)}>
                    <i aria-hidden="true">{isOpen ? "▾" : "▸"}</i> <b>{field}</b>
                  </button>
                </td>
                <td>{address ?? "–"}</td>
                <td>
                  {roads[0]}{" "}
                  <small title={roads.slice(1).join("\n")}>
                    {roads.length > 1
                      ? `and ${roads.length - 1} more`
                      : at.length > 0 && `${distance(Math.min(...at))} to ${distance(Math.max(...at))}`}
                  </small>
                </td>
                <td>
                  {load === undefined ? "–" : percent(load)}
                  {load !== undefined && <Bar share={load / 1_000} />}
                </td>
                <td>
                  {used === undefined ? "–" : percent(used * 1_000)}
                  {used !== undefined && <Bar share={used} />}
                </td>
                <td>
                  {cabinet.devices.length}
                  {most !== undefined && <small> of {most}</small>}
                  {guests > 0 && <span className="chip wait">{guests} taken over</span>}
                  {held.length > 0 && <HeldChip count={held.length} />}
                  {away > 0 && <span className="chip wait">{away} moved away</span>}
                </td>
                <td>{bad.length > 0 ? <span className="chip bad">{bad.length}</span> : 0}</td>
                <td>{lasting(Number(cabinet.heardMsAgo))}</td>
                <td>
                  <span className={chip}>{state}</span>
                </td>
              </tr>
              {isOpen && (
                <tr className="detail">
                  <td colSpan={heads.length}>
                    <Details site={site} cabinet={cabinet} machine={machine} signs={signs} held={held} sharing={sharing} />
                  </td>
                </tr>
              )}
            </>
          ) };
        })} />
    </div>
  );
}
