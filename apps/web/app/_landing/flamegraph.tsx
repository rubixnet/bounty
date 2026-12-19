"use client";

import { useRef, useState, type KeyboardEvent } from "react";
import { agentMinutes, humanMinutes, mutations } from "./demo-data";

function activateOnSpace(event: KeyboardEvent<HTMLAnchorElement>) {
  if (event.key === " ") {
    event.preventDefault();
    event.currentTarget.click();
  }
}

export function Flamegraph() {
  const scrubber = useRef<HTMLInputElement>(null);
  const [minute, setMinute] = useState(9);
  const [pinned, setPinned] = useState(false);
  const time = `14:${String(minute).padStart(2, "0")} UTC`;
  const human = minute < 12 || minute >= 42 ? 60 : 0;
  const agent = minute >= 6 && minute < 48 ? 60 : 0;
  const unverified = minute === 13 ? 30 : minute >= 14 && minute < 42 ? 60 : 0;
  const cursor = minute * 10 + 5;

  function inspect(interval: boolean) {
    setPinned(interval);
    setMinute(interval ? 12 : 9);
    scrubber.current?.focus();
  }

  return (
    <section aria-labelledby="flamegraph" className="min-w-0 py-4 lg:col-span-7">
      <div className="border-y border-ink bg-panel px-3 sm:px-4">
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-b border-divider py-2 font-mono text-xs tracking-wide uppercase">
          <h2 id="flamegraph" className="m-0 font-mono text-xs font-bold">Three-clock Flamegraph</h2>
          <span className="text-muted">Sample reviewer view</span>
        </div>
        <div className="flex items-stretch gap-3 pt-2 pb-1">
          <div aria-hidden="true" className="flex shrink-0 flex-col font-mono text-xs">
            <span className="text-muted">UTC</span>
            <div className="grid grow grid-rows-3 items-center">
              <span>Human <b className="hidden sm:inline">{humanMinutes}m</b></span>
              <span className="text-action">Agent <b className="hidden sm:inline">{agentMinutes}m</b></span>
              <span>Files</span>
            </div>
          </div>
          <div className="min-w-0 grow">
            <div aria-hidden="true" className="relative flex justify-between font-mono text-xs text-muted">
              <span>14:00</span><span className="absolute left-1/4 hidden -translate-x-1/2 sm:inline">14:15</span>
              <span>14:30</span><span className="absolute left-3/4 hidden -translate-x-1/2 sm:inline">14:45</span><span>15:00</span>
            </div>
            <div className="relative has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-action">
              <svg viewBox="0 0 600 180" className="block w-full" role="img" aria-labelledby="hour-description">
                <title id="hour-description">
                  60 Work Buckets, 14:00–15:00 UTC. Human Active Time 30m, 14:00–14:12 and
                  14:42–15:00. Agent Compute Time 42m, 14:06–14:48. Inset shows Unverified
                  Autonomous Time from 14:13:30 to 14:42. Histogram shows File Mutations per minute.
                </title>
                <path d="M0 0v164M150 0v164M300 0v164M450 0v164M600 0v164" strokeDasharray="4 4" className="stroke-divider" />
                {pinned && <rect x="120" width="300" height="164" className="fill-action/10 stroke-action" />}
                <path d="M0 13h120v34H0zM420 13h180v34H420z" className="fill-ink" />
                <rect x="60" y="63" width="420" height="40" className="fill-action" />
                <rect x="135" y="75" width="285" height="16" className="fill-panel" />
                {mutations.map((count, index) => count > 0 && (
                  <rect key={index} x={index * 10 + 1} y={156 - count * 5} width="8" height={count * 5} className="fill-ink" />
                ))}
                <path d="M0 168h600" className="stroke-ink" />
                <g transform={`translate(${cursor} 0)`}>
                  <path d="M0 0v168" className="stroke-panel" strokeWidth="5" />
                  <path d="M0 0v168" className="stroke-action" strokeWidth="2" />
                  <path d="M0 160l8 8-8 8-8-8z" className="fill-action" />
                </g>
              </svg>
              <input
                ref={scrubber}
                id="sample-minute"
                type="range"
                min="0"
                max="59"
                step="1"
                aria-label="Inspect minute"
                aria-valuetext={`${time}, ${human}s human, ${agent}s agent, ${unverified}s unverified, ${mutations[minute]} file mutations`}
                value={minute}
                onChange={(event) => setMinute(event.currentTarget.valueAsNumber)}
                className="absolute inset-0 h-full w-full cursor-ew-resize opacity-0"
              />
            </div>
          </div>
        </div>
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 border-y border-divider py-1 font-mono text-xs">
          <strong className="text-sm">{time}</strong>
          <span>{human}s human</span>
          <span className="text-action">{agent}s agent</span>
          <span>{unverified}s unverified</span>
          <span>{mutations[minute]} {mutations[minute] === 1 ? "mutation" : "mutations"}</span>
        </div>
        <div className="mt-2 flex flex-wrap justify-between gap-x-2 gap-y-1 text-xs text-muted">
          <span>Agent inset · Unverified Autonomous Time</span>
          <span>File Mutations · Change Velocity</span>
        </div>
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 pt-3 text-sm">
          <a
            href="#sample-minute"
            aria-current={pinned}
            aria-describedby="sample-finding"
            className="font-bold"
            onClick={(event) => { event.preventDefault(); inspect(true); }}
            onKeyDown={activateOnSpace}
          >
            Rank #1 · Activity without file changes
          </a>
          <a
            href="#sample-minute"
            aria-current={!pinned}
            onClick={(event) => { event.preventDefault(); inspect(false); }}
            onKeyDown={activateOnSpace}
          >
            Full hour
          </a>
        </div>
        <div id="sample-finding" className="mt-1 font-mono text-xs">Yellow · 30 min · 14:12–14:42 UTC</div>
        <p className="mt-1 mb-3 text-xs leading-normal text-muted">
          Traction recorded activity during this stretch without any recorded file changes or commits.
          Check what was running during this time.
        </p>
      </div>
    </section>
  );
}
