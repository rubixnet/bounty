"use client";

import { useState } from "react";
import { Switch, Tabs } from "./controls";
import { frameRecord, heartbeatExcerpt, localEvent } from "./demo-data";

function Example({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <>
      <p className="mb-3 font-mono text-xs tracking-wide text-muted uppercase wrap-anywhere">{title}</p>
      <code className="block min-w-0 rounded-none bg-transparent p-0 font-mono text-xs leading-relaxed tabular-nums wrap-anywhere sm:text-sm">
        {children}
      </code>
    </>
  );
}

function FrameDemo({ redacted, setRedacted }: {
  redacted: boolean;
  setRedacted: (value: boolean) => void;
}) {
  const changed = redacted ? "border-b border-action font-bold text-action" : "";
  return (
    <>
      <Example title="FrameEntry · Schema 2">
        {"{"}<span className={changed}>{redacted ? '"reason":"user"' : '"reason":null'}</span>
        {","}{frameRecord}{","}
        <span className={changed}>{redacted ? '"redacted":true' : '"redacted":false'}</span>{"}"}
      </Example>
      <dl className="my-4 border-t border-divider text-xs sm:text-sm">
        {[
          ["bundle.json · Signed Frame Record", "Unchanged"],
          ["frame_hash", "Unchanged"],
          ["frames/1800000000123-00.webp", redacted ? "Removed" : "Included"],
          ["frames/1800000000123-00.salt · 16 bytes", redacted ? "Removed" : "Included"],
        ].map(([file, state]) => (
          <div key={file} className="flex justify-between gap-2 border-b border-divider py-2">
            <dt className="min-w-0 wrap-anywhere">{file}</dt>
            <dd className={state === "Removed" ? changed : ""}>{state}</dd>
          </div>
        ))}
      </dl>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <Switch label="Redact sample Frame" checked={redacted} onChange={setRedacted}>
          Redact sample Frame
        </Switch>
        <span aria-live="polite" className="font-mono font-bold">{redacted ? 100 : 0}% redacted</span>
      </div>
      <p className="mt-3 mb-0 text-muted">
        Real Redaction permanently deletes the pixels and salt. Toggle again to reset this sample.
      </p>
    </>
  );
}

export function PrivacyInspector() {
  const [redacted, setRedacted] = useState(false);
  return (
    <section aria-labelledby="privacy" className="grid gap-6 border-t border-ink py-8 md:grid-cols-12 md:py-12">
      <div className="min-w-0 text-sm leading-normal md:col-span-5 md:text-md">
        <div className="mb-2 font-mono text-xs tracking-wide text-action uppercase">01 / Privacy</div>
        <h2 id="privacy" className="font-sans text-xl font-bold tracking-tight md:text-heading">
          What Leaves Your Laptop
        </h2>
        <p>Raw prompts, file contents and tool output never enter activity records.</p>
        <p>After Pairing, Traction syncs activity summaries, Project names and paths, and your OS username.</p>
        <p className="mb-0 text-muted">
          Visual Proof Mode is off by default. Frames stay in your local Vault until you explicitly submit them.
        </p>
      </div>
      <div className="min-w-0 md:col-span-7">
        <Tabs id="privacy" label="Sample activity records" tabs={[
          { label: "On device", content: <Example title="TractionEvent · Local-only sample">{localEvent}</Example> },
          { label: "Paired sync", content: (
            <Example title="HeartbeatRequest excerpt · Chain Tip and Work Bucket">{heartbeatExcerpt}</Example>
          ) },
          { label: "Submitted bundle", content: <FrameDemo redacted={redacted} setRedacted={setRedacted} /> },
        ]} />
      </div>
    </section>
  );
}
