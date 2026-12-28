import { type ReactNode, useCallback, useEffect, useMemo, useState } from "react";
import { AlarmsPage, News, useSound } from "./Alarms";
import { isNew } from "./alarms";
import { Api, type Cabinet, type Detectors, Refused, type Road, type StandingAlarm, type View, isDemo } from "./api";
import { DetectorsPage } from "./Detectors";
import { cameraState, loopsState } from "./detectors";
import { type Line, type MapFile, lines } from "./geometry";
import { Hand } from "./faces";
import { useKept } from "./kept";
import { Operations, type Request } from "./Operations";
import { CabinetsPage } from "./FieldProcessors";
import { IncidentsPage, RoadPage, ServersPage } from "./pages";
import { type Show, SignsPage } from "./Signs";
import { Simulator } from "./Simulator";
import { type Sign, catalog, health } from "./signs";

const TOKEN = "caudalis-token";
/** Without an answer for so long, there is no connection. */
const SLOW_MS = 2_500;

/** From the link of `just demo`, and then only in this tab. */
function givenToken(): string {
  const token = new URLSearchParams(location.hash.slice(1)).get("token");
  if (token) {
    sessionStorage.setItem(TOKEN, token);
    history.replaceState(null, "", location.pathname);
  }
  return sessionStorage.getItem(TOKEN) ?? "";
}

/** What every page has to work with. */
export interface Site {
  api: Api;
  road: Road;
  map: Map<string, Line>;
  signs: Map<string, Sign>;
  view: View;
  cabinets: Cabinet[];
  /** What is wrong now, or nobody has acknowledged. */
  alarms: StandingAlarm[];
  /** What cameras see and road loops measure. */
  detectors: Detectors;
  /** The clock of the server. That of this computer may be wrong. */
  nowMs: number;
  /** The road that a corridor is, in words. */
  names: (corridor: string) => string;
  /** Asks the platform again at once. */
  look: () => Promise<void>;
}

const PAGES = [
  ["operations", "Operations", "M12 21s7-6.2 7-11.5A7 7 0 0 0 5 9.5C5 14.8 12 21 12 21zM12 12a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5z"],
  ["alarms", "Alarms", "M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15zM10 20.5h4"],
  ["incidents", "Incidents", "M12 4 21 20H3zM12 10v4M12 17v.5"],
  ["signs", "Signs", "M4 5h16v10H4zM9 15v5M15 15v5M12 8v4"],
  ["detectors", "Detectors", "M3 7h11v9H3zM14 10l6-3v9l-6-3M8.5 16v4M5.5 20h6"],
  ["cabinets", "Field processors", "M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4"],
  ["servers", "Servers", "M4 4h16v7H4zM4 13h16v7H4zM7.5 7.5h.5M7.5 16.5h.5"],
  ["road", "Road", "M8 3 5 21M16 3l3 18M12 4v3M12 10.5v3M12 17v3"],
  ["simulator", "Simulator", "M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5v5M9 14.5v5"],
] as const;
type Page = (typeof PAGES)[number][0];

/** Such as `#/signs?find=fp1` or `#/signs?show=hand`. */
function route(): { page: Page; find: string; show: Show } {
  const [path, query] = location.hash.replace(/^#\/?/, "").split("?");
  const page = PAGES.find(([id]) => id === path)?.[0] ?? "operations";
  const asked = new URLSearchParams(query);
  const show = (["problems", "hand", "plan"] as const).find((one) => one === asked.get("show")) ?? "all";
  return { page, find: asked.get("find") ?? "", show };
}

export function App() {
  const [token, setToken] = useState(givenToken);
  const [asks, setAsks] = useState(!token);
  const [problem, setProblem] = useState("");
  const [typed, setTyped] = useState("");
  const api = useMemo(() => new Api(token), [token]);
  const onStranger = useCallback(() => {
    setProblem("The platform does not know this token. Each start of the demonstration has a new one.");
    setAsks(true);
  }, []);

  if (!asks) return <Shell api={api} onStranger={onStranger} />;
  return (
    <form
      className="sign-in card"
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
      <p>With the demonstration, open the link that it printed.</p>
    </form>
  );
}

/** Asks again and again, a second after each answer. */
export function useEvery(ask: () => Promise<void>) {
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    let over = false;
    const next = async () => {
      await ask();
      if (!over) timer = setTimeout(next, 1_000);
    };
    void next();
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [ask]);
}

function Shell({ api, onStranger }: { api: Api; onStranger: () => void }) {
  const [{ page, find, show }, setRoute] = useState(route);
  const [demo, setDemo] = useState(false);
  const [road, setRoad] = useState<Road>();
  const [map, setMap] = useState<Map<string, Line>>();
  const [view, setView] = useState<View>();
  const [cabinets, setCabinets] = useState<Cabinet[]>([]);
  const [alarms, setAlarms] = useState<StandingAlarm[]>();
  const [detectors, setDetectors] = useState<Detectors>({ sources: [], cameras: [], loops: [] });
  const [nowMs, setNowMs] = useState(0);
  const [sound, setSound] = useKept("alarm-sound", false);
  useSound(alarms, sound);
  const [lost, setLost] = useState(false);
  const [request, setRequest] = useState<Request>();
  const [wide, setWide] = useKept("pages", true);
  // The map is kept while another page is open, with what was being planned on it.
  const [opened, setOpened] = useState(page === "operations");

  useEffect(() => {
    const change = () => setRoute(route());
    addEventListener("hashchange", change);
    return () => removeEventListener("hashchange", change);
  }, []);
  useEffect(() => {
    if (page === "operations") setOpened(true);
  }, [page]);

  const look = useCallback(async () => {
    // Nobody should take for current what a server that is gone said last.
    const slow = setTimeout(() => setLost(true), SLOW_MS);
    try {
      if (!map) {
        const [file, isIt] = await Promise.all([fetch("/map.geojson"), isDemo()]);
        setDemo(isIt);
        setMap(lines((await file.json()) as MapFile));
      }
      const [seen, known, wrong, traffic] = await Promise.all([api.view(), api.cabinets(), api.alarms(), api.detectors()]);
      // Another version of the road has other signs. Until it is here, the pages stay as they are.
      if (!road || (seen.status?.road && seen.status.road.version !== road.version)) setRoad(await api.road());
      setView(seen);
      setCabinets(known.cabinets);
      setAlarms(wrong.alarms);
      setDetectors(traffic);
      setNowMs(Number(wrong.nowMs));
      setLost(false);
    } catch (error) {
      setLost(true);
      if (error instanceof Refused && error.status === 401) onStranger();
    } finally {
      clearTimeout(slow);
    }
  }, [api, map, road, onStranger]);
  useEvery(look);

  const signs = useMemo(() => catalog(road), [road]);
  const names = useCallback((corridor: string) => map?.get(corridor)?.name ?? corridor, [map]);
  const site: Site | undefined = road && map && view && alarms && { api, road, map, signs, view, cabinets, alarms, detectors, nowMs, names, look };

  const status = view?.status;
  const devices = new Map(view?.devices.map((d) => [d.report?.deviceId ?? "", d]));
  const bad = view ? [...signs.values()].filter((s) => ["fault", "silent", "refuses"].includes(health(devices.get(s.id), s))) : [];
  const held = [...signs.keys()].filter((id) => devices.get(id)?.report?.slots?.operator);
  const counts: Partial<Record<Page, number>> = {
    alarms: alarms?.filter(isNew).length,
    incidents: view?.plans.length,
    signs: bad.length,
    detectors:
      detectors.cameras.filter((one) => cameraState(one) === "sees").length +
      detectors.loops.filter((one) => loopsState(one) === "congested").length,
    cabinets: cabinets.filter((c) => c.silent || c.unsaved).length,
  };

  const onMap = (request: Request) => {
    setRequest(request);
    location.hash = "/operations";
  };
  const content = (site: Site): ReactNode => {
    switch (page) {
      case "incidents":
        return <IncidentsPage site={site} onMap={onMap} />;
      case "signs":
        return <SignsPage key={`${find} ${show}`} site={site} find={find} show={show} onMap={onMap} />;
      case "detectors":
        return <DetectorsPage site={site} onMap={onMap} />;
      case "cabinets":
        return <CabinetsPage site={site} />;
      case "servers":
        return <ServersPage site={site} />;
      case "road":
        return <RoadPage site={site} onMap={onMap} />;
      case "alarms":
        return <AlarmsPage site={site} onMap={onMap} sound={sound} setSound={setSound} />;
      default:
        return null;
    }
  };

  return (
    <div className={wide ? "shell" : "shell narrow"}>
      <nav aria-label="Pages">
        <h1>{wide ? "Caudalis" : "C"}</h1>
        {PAGES.filter(([id]) => id !== "simulator" || demo).map(([id, name, icon]) => (
          <a key={id} href={`#/${id}`} title={wide ? undefined : name} aria-label={name} aria-current={page === id ? "page" : undefined}>
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d={icon} />
            </svg>
            <span>{name}</span>
            {Boolean(counts[id]) && <b className={id === "incidents" ? "count" : "count bad"}>{counts[id]}</b>}
          </a>
        ))}
        <button type="button" className="fold-pages" aria-expanded={wide} aria-label={wide ? "Hide the names of the pages" : "Show the names of the pages"} title={wide ? "Hide the names of the pages" : "Show the names of the pages"} onClick={() => setWide(!wide)}>
          {wide ? "« Hide" : "»"}
        </button>
      </nav>
      <header>
        <h2>{PAGES.find(([id]) => id === page)?.[1]}</h2>
        <span className={lost || !status?.inControl ? "state bad" : "state"}>
          {lost
            ? "No connection. What you see may be old."
            : status?.inControl
              ? `Site ${status.siteInControl.toUpperCase()} in control`
              : status?.siteInControl
                ? `Site ${status.siteInControl.toUpperCase()} has control, not this one`
                : "Nobody has control yet"}
        </span>
        {held.length > 0 && (
          <a className="held-news" href="#/signs?show=hand" title={held.join(", ")}>
            <Hand /> {held.length} {held.length === 1 ? "sign" : "signs"} set by an operator
          </a>
        )}
        {page !== "alarms" && alarms && <News alarms={alarms} />}
        {demo && <span className="badge">Simulation, no real signs</span>}
      </header>
      <div className="page">
        {page === "simulator" ? (
          demo && <Simulator />
        ) : (
          <>
            {!site && <p className="empty">{lost ? "The platform does not answer. Trying again." : "Loading the road…"}</p>}
            {site && content(site)}
          </>
        )}
        {site && opened && <Operations site={site} hidden={page !== "operations"} request={request} />}
      </div>
    </div>
  );
}
