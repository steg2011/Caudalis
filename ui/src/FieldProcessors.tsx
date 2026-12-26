// The page on which field processors are watched and managed (spec 041).

import { Fragment, useCallback, useState } from "react";
import { type Site, useEvery } from "./App";
import type { Cabinet, FieldOrder, FieldOrderState, Machine, MachineService } from "./api";
import { Table, useAction } from "./pages";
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
  };
  const drives = "The signs that it drives keep what they show, and cannot be changed for a few seconds.";
  return {
    title: `Restart ${service.name} on ${field}?`,
    means: about[service.name] ?? (service.deviceIds.length > 0 ? drives : "No sign depends on it."),
    yes: "Restart",
    order: { restartService: service.name },
  };
}

function Services({ machine, busy, ask, give }: {
  machine: Machine;
  busy: boolean;
  ask: (question: Question) => void;
  give: (order: FieldOrder) => void;
}) {
  const field = machine.report.fieldProcessorId;
  const rows = (services: MachineService[]) =>
    services.map((service) => {
      const [state, chip] = (service.enabled ? STATES[service.state] : ["Off", "chip"]) ?? ["Not known", "chip"];
      const needed = service.deviceIds.length;
      const off = busy || machine.silent;
      return (
        <tr key={service.name}>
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
            {!service.feature ? "Always on" : needed > 0 ? `${needed} sign${needed > 1 ? "s" : ""}` : <small>Not needed here</small>}
          </td>
          <td className="actions">
            {service.feature && (
              <button
                type="button"
                disabled={off || (service.enabled && needed > 0)}
                title={service.enabled && needed > 0 ? "Signs of this field processor need it" : undefined}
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
      );
    });
  const heads = (first: string) => [first, "State", "For", "CPU", "Memory", "Used by", ""];
  const { services } = machine.report;
  return (
    <>
      <div>
        <h4>Features</h4>
        <Table heads={heads("Feature")} none="It has none.">
          {rows(services.filter((s) => s.feature))}
        </Table>
      </div>
      <div>
        <h4>Services</h4>
        <Table heads={heads("Service")} none="It has none.">
          {rows(services.filter((s) => !s.feature))}
        </Table>
      </div>
    </>
  );
}

function Details({ site, cabinet, machine, signs, held }: {
  site: Site;
  cabinet: Cabinet;
  machine?: Machine;
  signs: Sign[];
  held: Sign[];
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
          <Services machine={machine} busy={busy} ask={setQuestion} give={give} />
        </>
      )}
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
          <Table heads={["Order", "By", "When", "Result"]} none="">
            {machine.orders.map((order) => {
              const [text, chip] = ANSWERS[order.state];
              return (
                <tr key={order.orderId}>
                  <td>{order.what}</td>
                  <td>{order.operator}</td>
                  <td>{lasting(Number(order.givenMsAgo))}</td>
                  <td>
                    <span className={chip}>{text}</span> {order.problem}
                  </td>
                </tr>
              );
            })}
          </Table>
        </div>
      )}
    </div>
  );
}

export function CabinetsPage({ site }: { site: Site }) {
  const { api } = site;
  const [machines, setMachines] = useState(new Map<string, Machine>());
  const [open, setOpen] = useState<string>();
  useEvery(
    useCallback(async () => {
      try {
        const known = (await api.machines()).machines;
        setMachines(new Map(known.map((machine) => [machine.report.fieldProcessorId, machine])));
      } catch {
        // The heading says that there is no connection.
      }
    }, [api]),
  );
  const devices = new Map(site.view.devices.map((d) => [d.report?.deviceId ?? "", d]));
  const simulated = [...machines.values()].some((machine) => machine.report.simulated);
  // fp2 before fp10.
  const cabinets = [...site.cabinets].sort((a, b) => a.fieldProcessorId.localeCompare(b.fieldProcessorId, "en", { numeric: true }));
  const heads = ["Field processor", "IP address", "Where", "CPU", "Memory", "Signs", "Not working", "Last heard", "State"];
  return (
    <div className="content">
      <p className="lead">
        A field processor stands at the road, drives the signs near it, and keeps them right when it loses every site. Select one to
        see its details, restart it, or switch features on where they are needed.
        {simulated && " This is a demonstration: the CPU, memory and addresses are simulated."}
      </p>
      <Table heads={heads} none="None has been heard since this server started.">
        {cabinets.map((cabinet) => {
          const field = cabinet.fieldProcessorId;
          const machine = machines.get(field);
          const signs = cabinet.devices.flatMap((id) => site.signs.get(id) ?? []);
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
          return (
            <Fragment key={field}>
              <tr className={isOpen ? "open" : undefined}>
                <td>
                  <button type="button" className="folder" aria-expanded={isOpen} onClick={() => setOpen(isOpen ? undefined : field)}>
                    <i aria-hidden="true">{isOpen ? "▾" : "▸"}</i> <b>{field}</b>
                  </button>
                </td>
                <td>{machine?.report.addresses[0]?.address.split("/")[0] ?? "–"}</td>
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
                <td>{cabinet.devices.length}</td>
                <td>{bad.length > 0 ? <span className="chip bad">{bad.length}</span> : 0}</td>
                <td>{lasting(Number(cabinet.heardMsAgo))}</td>
                <td>
                  <span className={chip}>{state}</span>
                </td>
              </tr>
              {isOpen && (
                <tr className="detail">
                  <td colSpan={heads.length}>
                    <Details site={site} cabinet={cabinet} machine={machine} signs={signs} held={held} />
                  </td>
                </tr>
              )}
            </Fragment>
          );
        })}
      </Table>
    </div>
  );
}
