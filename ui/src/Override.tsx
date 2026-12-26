import { useState } from "react";
import type { Site } from "./App";
import type { OutputValue } from "./api";
import { Face } from "./faces";
import { type Sign, requested, same } from "./signs";
import { ValuePicker } from "./ValuePicker";

/** Which signs of a group are meant: all of them, or one. */
export function Whom({ group, one, choose }: { group: string[]; one?: string; choose: (one?: string) => void }) {
  if (group.length < 2) return null;
  return (
    <div className="picker" role="group" aria-label="Which signs">
      <button type="button" aria-pressed={one === undefined} onClick={() => choose(undefined)}>
        {group.length === 2 ? "Both signs" : `All ${group.length} signs`}
      </button>
      {group.map((id) => (
        <button key={id} type="button" aria-pressed={one === id} onClick={() => choose(id)}>
          Only {id}
        </button>
      ))}
    </div>
  );
}

/** Sets signs by hand at once, or gives them back (INV-10: before every plan). A group is set together, unless
 * somebody wants only one of it. */
export function Override({ site, sign }: { site: Site; sign: Sign }) {
  const group = sign.group.length > 0 ? sign.group : [sign.id];
  const [one, setOne] = useState<string>();
  const meant = one ? [one] : group;
  const slotsOf = (id: string) => site.view.devices.find((d) => d.report?.deviceId === id)?.report?.slots;
  const held = meant.filter((id) => slotsOf(id)?.operator);
  const first = slotsOf(meant[0]!)?.operator ?? undefined;
  const [value, setValue] = useState<OutputValue | undefined>(
    meant.every((id) => same(slotsOf(id)?.operator, first)) ? first : undefined,
  );
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const act = async (action: (id: string) => Promise<unknown>, ids: string[]) => {
    setBusy(true);
    setNote("");
    const asked = await Promise.allSettled(ids.map(action));
    const failed = asked.flatMap((answer, i) =>
      answer.status === "rejected" ? [`${ids[i]}: ${(answer.reason as Error).message}`] : [],
    );
    setNote(failed.join(". "));
    await site.look();
    setBusy(false);
  };
  const devices = new Map(site.view.devices.map((d) => [d.report?.deviceId, d]));
  const atCabinet = meant.some((id) => requested(devices.get(id), site.signs.get(id)).by === "cabinet");
  return (
    <div className="override">
      <Whom group={group} one={one} choose={setOne} />
      <p>
        {atCabinet
          ? "Somebody at the cabinet has set this sign. It shows what you set here once they give it back."
          : held.length > 0
            ? `Set by an operator${held.length < meant.length ? `: ${held.join(", ")}` : ""}. It stays like this, whatever plans want, until you release it.`
            : "What you set here goes before every plan, and stays until you release it."}
      </p>
      <ValuePicker sign={sign} value={value} pick={setValue} />
      <div className="do">
        <button
          type="button"
          className="main"
          disabled={busy || !value}
          onClick={() => value && void act((id) => site.api.setSign(id, value), meant)}
        >
          Set now {value && <Face id={meant.join(", ")} kind={sign.kind} shown={{ value, dark: false }} />}
        </button>
        <button
          type="button"
          disabled={busy || held.length === 0}
          onClick={() => void act((id) => site.api.releaseSign(id), held).then(() => setValue(undefined))}
        >
          Release
        </button>
      </div>
      {note && (
        <p className="error" role="alert">
          {note}
        </p>
      )}
    </div>
  );
}
