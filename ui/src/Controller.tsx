// A simulated sign as somebody in front of it sees it, and what went over the line to its controller (specs 039, 040).

import { useCallback, useEffect, useRef, useState } from "react";
import { useEvery } from "./App";
import { type SignFace, signFace } from "./api";

/** The colour codes of the RTA protocol, which are also those of NTCIP 1203. */
const COLOURS = ["#1a1a1a", "#ff3b30", "#ffd60a", "#34c759", "#5ac8fa", "#3478f6", "#ff5ac8", "#ffffff", "#ff9500", "#ffb300"];

const KINDS = { VMS: "Variable message sign", LUMS: "Lane use management sign", VSS: "Variable speed sign" };

function Pixels({ face }: { face: SignFace }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const { pixels, rows, columns, ring } = face;
  useEffect(() => {
    const draw = canvas.current?.getContext("2d");
    if (!draw) return;
    const dot = 5;
    draw.clearRect(0, 0, columns * dot, rows * dot);
    for (const [at, code] of [...atob(pixels ?? "")].entries()) {
      draw.fillStyle = COLOURS[code.charCodeAt(0)] ?? "#ffffff";
      draw.beginPath();
      draw.arc(((at % columns) + 0.5) * dot, (Math.floor(at / columns) + 0.5) * dot, dot * 0.42, 0, 2 * Math.PI);
      draw.fill();
    }
  }, [pixels, rows, columns]);
  return (
    <span className={ring ? "matrix ring" : "matrix"}>
      <canvas ref={canvas} width={columns * 5} height={rows * 5} aria-label="The pixels of the sign" />
    </span>
  );
}

export function Controller({ sign, close }: { sign: string; close: () => void }) {
  const [face, setFace] = useState<SignFace>();
  const [note, setNote] = useState("");
  const look = useCallback(async () => {
    try {
      setFace(await signFace(sign));
      setNote("");
    } catch (error) {
      setNote((error as Error).message);
    }
  }, [sign]);
  useEvery(look);
  return (
    <section className="card">
      <h3>
        {sign}
        <button type="button" onClick={close}>
          Close
        </button>
      </h3>
      {note && (
        <p className="error" role="alert">
          {note}
        </p>
      )}
      {face && (
        <div className="controller">
          {face.lines.length > 0 ? <pre className="matrix">{face.lines.join("\n")}</pre> : <Pixels face={face} />}
          <div>
            <p>
              <b>{KINDS[face.kind]}</b>, {" "}
              {face.protocol === "NTCIP" ? "with a controller of its own." : `sign ${face.number} of controller ${face.controller}, address ${face.address}.`}{" "}
              <span className={face.online ? "chip ok" : "chip bad"}>{face.online ? "Online" : "Offline"}</span>
            </p>
            <p>The last {face.protocol === "NTCIP" ? "messages of NTCIP 1203" : "packets of the RTA protocol"}, between the driver and the simulated controller:</p>
            <ol className="packets">
              {face.packets.map((packet, at) => (
                <li key={at}>
                  <b>{packet.sent ? "Driver" : "Sign"}</b>
                  <code title={packet.text}>{packet.text}</code>
                </li>
              ))}
            </ol>
          </div>
        </div>
      )}
    </section>
  );
}
