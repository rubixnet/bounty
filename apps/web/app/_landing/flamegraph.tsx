"use client";

import { useRef, useState, type ReactNode } from "react";
import { activateOnSpace, Pip, RadioGroup, useWorkbench } from "@traction/ui";
import { clockDuration, modes, sessions, type Mode } from "./demo-data";

const tracks = ["Human Active", "Agent Assisted", "Unverified Autonomous", "Change Velocity"];
const paints = ["text-ink", "text-agent", "text-muted", "text-verified"];

export function Flamegraph({ installer }: { installer: ReactNode }) {
  const { ready } = useWorkbench();
  const scrubber = useRef<HTMLInputElement>(null);
  const [mode, setMode] = useState<Mode>("ai_paired");
  const session = sessions[mode];
  const [minute, setMinute] = useState(session.minute);
  const [pinned, setPinned] = useState(false);
  const { bins, totals, finding } = session;
  const { human, agent, unverified, files } = bins[minute];
  const time = `14:${String(minute).padStart(2, "0")} UTC`;
  const duration = totals.map(clockDuration);
  const summary = `${duration[0]} human, ${duration[1]} agent, ${duration[2]} unverified`;
  const readout = `${time}, ${human}s human, ${agent}s agent, ${unverified}s unverified, ${files} file mutations`;

  function select(next: Mode) {
    setMode(next);
    setMinute(sessions[next].minute);
    setPinned(false);
  }

  function inspect(pin: boolean) {
    setPinned(pin);
    setMinute(pin && finding ? Math.floor(finding.at) : session.minute);
    scrubber.current?.focus();
  }

  // The hatched span begins at the end of a partially unverified minute.
  const segments = (clock: "human" | "agent" | "unverified", y: number) =>
    bins.reduce<{ start: number; end: number }[]>((runs, bin, i) => {
      const width = bin[clock] / 6;
      if (!width) return runs;
      const start = i * 10 + (clock === "unverified" ? 10 - width : 0);
      const end = start + width;
      const last = runs.at(-1);
      if (last?.end === start) last.end = end;
      else runs.push({ start, end });
      return runs;
    }, []).map(({ start, end }) => `M${start} ${y}h${end - start}v16h-${end - start}z`).join("");

  return (
    <div className="workbench-material workbench-deck min-w-0">
      <section id="review-sample" aria-labelledby="flamegraph" className="min-w-0 px-3 sm:px-4">
        <header className="flex flex-wrap items-center justify-between gap-x-4 border-b border-divider">
          <div className="flex flex-wrap items-baseline gap-x-3 py-2">
            <h2 id="flamegraph" className="m-0 text-lg font-semibold tracking-tight">Session timeline</h2>
            <span className="hardware-label text-muted">Sample reviewer view</span>
          </div>
          <Pip mood={mode} />
        </header>

        <div className="session-deck">
          <div className="session-modes">
            {ready ? <RadioGroup label="Sample scenario" choices={modes} value={mode} onChange={select} /> :
              <p className="m-0 text-sm font-semibold">{modes[mode]}</p>}
          </div>

          <div className="min-w-0">
            <div className="session-plot">
              <div className="session-scale font-mono text-xs text-muted" aria-hidden="true">
                <span>14:00 UTC</span><span>14:30</span><span>15:00</span>
              </div>
              <ul className="session-labels m-0 list-none p-0">
                {tracks.map((label, i) => (
                  <li key={label} className="min-w-0">
                    <span className={`text-xs font-medium ${paints[i]}`}>{label}</span>
                    {i < duration.length
                      ? <strong className="font-mono text-base font-semibold text-ink">{duration[i]}</strong>
                      : <span className="text-xs text-muted">files/min</span>}
                  </li>
                ))}
              </ul>
              <div id="sample-minute" className="session-chart workbench-well relative has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-action">
                <svg viewBox="0 0 600 120" preserveAspectRatio="none" className="block h-full w-full" role="img" aria-labelledby="hour-description">
                  <title id="hour-description">{`${modes[mode]}, 14:00–15:00 UTC. ${summary}. ${finding?.reason ?? "No sample finding"}.`}</title>
                  <defs>
                    <pattern id="timeline-hatch" patternUnits="userSpaceOnUse" width="8" height="8" patternTransform="rotate(45)">
                      <path d="M0 0v8" strokeWidth="3" className="stroke-muted" />
                    </pattern>
                  </defs>
                  <path d="M0 30h600M0 60h600M0 90h600M0 119h600M150 0v120M300 0v120M450 0v120" className="stroke-muted/40" />
                  {pinned && finding && <rect x={finding.at * 10} width={(finding.end - finding.at) * 10} height="120" className="fill-signal/10 stroke-signal" />}
                  <path d={segments("human", 7)} className="fill-ink" />
                  <path d={segments("agent", 37)} className="fill-agent" />
                  <path d={segments("unverified", 37)} className="fill-panel" />
                  <path d={segments("unverified", 37)} fill="url(#timeline-hatch)" />
                  <path d={segments("unverified", 67)} fill="url(#timeline-hatch)" />
                  <path d={segments("unverified", 67)} className="fill-none stroke-muted" />
                  <path d={bins.map(({ files }, i) => files ? `M${i * 10 + 1} 119v-${files * 3}h7v${files * 3}z` : "").join("")} className="fill-verified" />
                  <path d={`M${minute * 10 + 5} 0v120`} className="stroke-panel" strokeWidth="5" />
                  <path d={`M${minute * 10 + 5} 0v120`} className="stroke-ink" strokeWidth="2" />
                </svg>
                {ready && <input ref={scrubber} type="range" min="0" max="59" step="1"
                  aria-label="Inspect minute" aria-valuetext={readout}
                  value={minute} onChange={(event) => setMinute(event.currentTarget.valueAsNumber)}
                  className="absolute inset-0 h-full w-full cursor-ew-resize opacity-0" />}
              </div>
              <div className="session-axis" aria-hidden="true">
                <svg viewBox="0 0 600 12" preserveAspectRatio="none" className="block h-full w-full">
                  {finding && <path d={`m${finding.at * 10} 0 6 6-6 6-6-6z`} className="fill-signal" />}
                </svg>
              </div>
            </div>
            <p className="m-0 flex flex-wrap items-baseline gap-x-3 font-mono text-xs text-muted">
              <strong className="text-ink">{time}</strong>
              <span>{human}s human</span><span>{agent}s agent</span><span>{unverified}s unverified</span>
              <span>{files} file mutations</span>
            </p>
            <div className="flex flex-wrap items-center justify-between gap-x-3">
              {finding ? (
                <a id="sample-pin" href={ready ? "#sample-minute" : "#sample-finding"}
                  aria-current={ready ? pinned : undefined} aria-controls={ready ? "sample-finding" : undefined}
                  aria-expanded={ready ? pinned : undefined}
                  className="inline-flex min-h-11 items-center gap-2 text-sm font-semibold text-signal"
                  onClick={(event) => { if (ready) { event.preventDefault(); inspect(true); } }}
                  onKeyDown={ready ? activateOnSpace : undefined}>
                  <span aria-hidden="true">◆</span>{finding.reason}
                </a>
              ) : <span id="sample-pin" className="text-sm text-muted">No sample finding</span>}
              {ready && <a href="#sample-minute" className="inline-flex min-h-11 items-center text-sm"
                onClick={(event) => { event.preventDefault(); inspect(false); }} onKeyDown={activateOnSpace}>Full hour</a>}
            </div>
          </div>
        </div>
        <p className="my-2 text-xs text-muted">
          {mode === "spoof_alert" && <strong className="text-signal">14:10–14:50 UTC excluded. </strong>}
          Agent Compute can overlap Human Active Time. Unverified time is part of Agent Compute. File changes alone don’t establish attention.
        </p>
      </section>

      {installer}

      <div id="sample-finding" hidden={!finding || (ready && !pinned)} className="border-t border-divider px-4 py-3">
        <p className="mb-1 text-xs font-semibold text-signal">Yellow · Anomaly Pin</p>
        <p className="m-0 text-sm text-muted">{finding?.detail}</p>
      </div>
    </div>
  );
}
