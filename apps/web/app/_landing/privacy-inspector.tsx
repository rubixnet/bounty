"use client";

import { useState } from "react";
import { activateOnSpace, useWorkbench } from "@traction/ui";
import { sampleFrameMarks } from "@traction/ui/profile-svg";
import { Switch, Tabs } from "./controls";
import { frames, heartbeatExcerpt, localEvent } from "./demo-data";

const labels = ["While you code", "Before you submit", "What gets synced"];

function Example({ id, ready, children }: { id: string; ready: boolean; children: string }) {
  const [open, setOpen] = useState(false);
  return (
    <div>
      <a href={`#${id}`} aria-controls={ready ? id : undefined} aria-expanded={ready ? open : undefined}
        className="inline-flex min-h-11 items-center text-sm font-medium"
        onKeyDown={ready ? activateOnSpace : undefined}
        onClick={ready ? (event) => { event.preventDefault(); setOpen(!open); } : undefined}>
        {open ? "Hide sample record" : "View sample record"}
      </a>
      <div id={id} className="sample-record workbench-well rounded-lg border border-divider p-3"
        hidden={ready && !open} data-static={!ready || undefined}>
        <code className="block bg-transparent p-0 font-mono text-xs leading-relaxed text-ink wrap-anywhere">{children}</code>
      </div>
    </div>
  );
}

export function PrivacyInspector() {
  const { ready } = useWorkbench();
  const [panel, selectPanel] = useState(0);
  const [selected, selectFrame] = useState(0);
  const [masks, setMasks] = useState(() => frames.map(() => false));
  const frame = frames[selected];
  const redacted = masks[selected];
  const masked = masks.filter(Boolean).length;

  function mask(index: number, checked: boolean) {
    setMasks(previous => previous.map((value, i) => i === index ? checked : value));
    selectFrame(index);
    selectPanel(1);
  }

  function recordPanel(index: number) {
    if (index === 0) return (
      <>
        <p className="m-0 text-muted">The local event records activity metrics and its working folder.</p>
        <Example id="privacy-local-record" ready={ready}>{localEvent}</Example>
      </>
    );

    if (index === 1) return (
      <>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Switch label="Redact sample Frame" checked={redacted} ready={ready}
            onChange={(checked) => mask(selected, checked)}>Redact sample Frame</Switch>
          <span className="font-mono text-xs">{redacted ? 100 : 0}% redacted</span>
        </div>
        <dl className="my-2 grid grid-cols-2 gap-2">
          {["Image", "Salt"].map(label => (
            <div className="flex flex-wrap justify-between gap-x-2 border-t border-divider py-2" key={label}>
              <dt className="text-muted">{label}</dt><dd className="m-0">{redacted ? "Removed" : "Included"}</dd>
            </div>
          ))}
        </dl>
        <p className="m-0 font-medium text-verified">Sample hash chain verified</p>
        <Example id="privacy-frame-record" ready={ready}>
          {`{"reason":${redacted ? '"user"' : "null"},${frame.record},"redacted":${redacted}}`}
        </Example>
      </>
    );

    return (
      <>
        <p className="mb-2 text-muted">After pairing, activity summaries, project names and paths, and your OS username sync. The server timestamps a signed record.</p>
        <p className="m-0 text-muted">Activity sync sends zero raw source code, prompts or keystrokes. It excludes browser tab contents and browsing history.</p>
        <Example id="privacy-sync-record" ready={ready}>{heartbeatExcerpt}</Example>
      </>
    );
  }

  return (
    <section aria-labelledby="privacy" className="hardware-shell pt-8 md:pt-12">
      <h2 id="privacy" className="hardware-heading mt-0 mb-3">What leaves your laptop.</h2>
      <div className="privacy-ledger workbench-material">
        <div className="min-w-0 p-3 sm:p-4">
          <dl className="m-0 grid gap-2 text-sm">
            <div className="privacy-fact">
              <dt className="font-semibold">On device</dt>
              <dd>Local tracking works offline. Screenshots are off by default.</dd>
            </div>
            <div className="privacy-fact">
              <dt className="font-semibold">After pairing</dt>
              <dd>Activity summaries, project names and paths, and your OS username sync. Raw source, prompts, keystrokes and browser tab contents stay out of activity sync.</dd>
            </div>
            <div className="privacy-fact">
              <dt className="font-semibold">On submission</dt>
              <dd>A screenshot you choose to submit may show code, keystroke results or browser tabs. Review Frames before sending a bundle.</dd>
            </div>
          </dl>
          <div className="mt-2">
            <Tabs id="privacy" label="What leaves your laptop" labels={labels} ready={ready}
              selected={panel} onSelect={selectPanel} render={recordPanel} />
          </div>
        </div>

        <div className="frame-bench min-w-0 p-3 sm:p-4">
          <div className="mb-2 flex flex-wrap items-baseline justify-between gap-x-2">
            <h3 className="m-0 font-semibold">Frame strip</h3>
            <span className="hardware-label text-muted">Illustrative · UTC</span>
          </div>
          <div role="group" aria-label="Sample Frame strip" className="grid grid-cols-3 gap-2">
            {frames.map(({ number, stamp }, index) => (
              <Switch key={number} label={`Mask Frame ${number}`} checked={masks[index]} ready={ready} tile
                onChange={(checked) => mask(index, checked)}>
                <span className={`frame-art workbench-well ${masks[index] ? "hardware-hatch" : ""}`}>
                  {masks[index] ? <span className="text-xs font-semibold">Masked</span> : (
                    <svg aria-hidden="true" viewBox="0 0 100 60" className="block w-full" fill="none" strokeWidth="2">
                      <path d="M10 10h80v40H10zM10 20h80" className="stroke-muted" />
                      <path d={sampleFrameMarks(index)} className="stroke-verified" />
                    </svg>
                  )}
                </span>
                <span className="frame-label" data-selected={selected === index}>
                  <span>Frame {number}</span><span>{stamp}</span>
                </span>
              </Switch>
            ))}
          </div>
          <div className="mt-2 flex flex-wrap items-baseline justify-between gap-x-2 text-xs">
            <span className="font-mono" role="status" aria-atomic="true">{masked} of 6 masked · Frame {frame.number} selected</span>
            <strong className="text-verified">✓ Hash chain intact</strong>
          </div>
          <p className="mt-2 mb-0 text-sm text-muted">Masking removes the image and salt. The signed record and its recorded hash stay in the bundle.</p>
        </div>
      </div>
    </section>
  );
}
