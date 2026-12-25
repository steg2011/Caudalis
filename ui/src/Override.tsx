import { useState } from "react";
import type { Site } from "./App";
import type { OutputValue } from "./api";
import { Face } from "./faces";
import { type Sign, requested } from "./signs";
import { ValuePicker } from "./ValuePicker";

/** Sets a sign by hand at once, or gives it back (INV-10: before every plan). */
export function Override({ site, sign }: { site: Site; sign: Sign }) {
  const device = site.view.devices.find((d) => d.report?.deviceId === sign.id);
  const slots = device?.report?.slots;
  const [value, setValue] = useState<OutputValue | undefined>(slots?.operator ?? undefined);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const act = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setNote("");
    try {
      await action();
    } catch (error) {
      setNote((error as Error).message);
    }
    await site.look();
    setBusy(false);
  };
  const { by } = requested(device, sign);
  return (
    <div className="override">
      <p>
        {by === "cabinet"
          ? "Somebody at the cabinet has set this sign. It shows what you set here once they give it back."
          : slots?.operator
            ? "Set by an operator. It stays like this, whatever plans want, until you release it."
            : "What you set here goes before every plan, and stays until you release it."}
      </p>
      <ValuePicker sign={sign} value={value} pick={setValue} />
      <div className="do">
        <button
          type="button"
          className="main"
          disabled={busy || !value}
          onClick={() => value && void act(() => site.api.setSign(sign.id, value))}
        >
          Set now{" "}
          {value && <Face id={sign.id} kind={sign.kind} shown={{ value, dark: false }} />}
        </button>
        <button
          type="button"
          disabled={busy || !slots?.operator}
          onClick={() => void act(() => site.api.releaseSign(sign.id)).then(() => setValue(undefined))}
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
