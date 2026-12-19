"use client";

import { useState } from "react";
import { profileCard, readmeBadge } from "@traction/ui/profile-svg";
import { BuildStory } from "../build-story";
import { Switch, Tabs } from "./controls";
import { agentMinutes, humanMinutes, profile } from "./demo-data";

function Craft() {
  const measures = [
    { label: "Logged Human Active Time", minutes: humanMinutes, fill: "fill-ink" },
    { label: "Credited Time", minutes: 21, fill: "fill-ink" },
    { label: "AI Leverage (Agent Compute Time)", minutes: agentMinutes, fill: "fill-action" },
  ];
  return (
    <>
      <p className="font-mono text-xs tracking-wide text-muted uppercase">Owner preview · One hour</p>
      {measures.map(({ label, minutes, fill }) => (
        <div key={label} className="mb-4">
          <div className="flex items-baseline justify-between gap-2">
            {label}<strong className="font-mono text-lg tabular-nums">{minutes}m</strong>
          </div>
          <svg aria-hidden="true" viewBox="0 0 60 1" preserveAspectRatio="none" className="h-2 w-full">
            <rect width="60" height="1" className="fill-divider" />
            <rect width={minutes} height="1" className={fill} />
          </svg>
        </div>
      ))}
      <div className="flex flex-wrap justify-between gap-2 border-y border-divider py-3">
        <span>Verification loops · <b>4 min</b></span><span>Rework signals · <b>3 min</b></span>
      </div>
      <p className="mt-3 mb-0 text-muted">
        Debugging signals count minutes containing evidence. A minute can contain both signals.
      </p>
    </>
  );
}

function Embeds() {
  const markdown = `[![Traction · Logged Human Active Time](${profile.url}/badge.svg)](${profile.url})`;
  return (
    <>
      <img
        src={`data:image/svg+xml,${encodeURIComponent(profileCard(profile))}`}
        alt={`Sample profile card · ${profile.projects[0].name} · ${profile.logged} Logged Human Active Time`}
      />
      <p className="my-3 text-muted">The profile card uses <code>card.svg</code>. GitHub READMEs use <code>badge.svg</code>.</p>
      <img
        src={`data:image/svg+xml,${encodeURIComponent(readmeBadge(profile))}`}
        alt={`Sample README badge · ${profile.logged} logged`}
      />
      <p className="mt-4 mb-1 font-bold">Sample Markdown</p>
      <code className="block bg-transparent p-0 font-mono text-xs leading-relaxed tabular-nums select-all wrap-anywhere sm:text-sm">
        {markdown}
      </code>
    </>
  );
}

export function ProfilePreview() {
  const [isPublic, setPublic] = useState(true);
  return (
    <section aria-labelledby="profile" className="grid gap-6 border-t border-ink py-8 md:grid-cols-12 md:py-12">
      <div className="min-w-0 text-sm leading-normal md:col-span-5 md:text-md">
        <div className="mb-2 font-mono text-xs tracking-wide text-action uppercase">02 / Sample profile</div>
        <h2 id="profile" className="font-sans text-xl font-bold tracking-tight md:text-heading">Build Story</h2>
        <p>
          See when you tried again after a change. Compare hands-on time with AI Leverage in
          your Craft Breakdown. Agent Compute Time can overlap with human work.
        </p>
        <Switch label="Public profile" checked={isPublic} onChange={setPublic}>
          {isPublic ? "Public" : "Private"}
        </Switch>
        <p className="mt-3 mb-0 text-sm text-muted">
          This switch previews sharing behavior with sample data. It does not modify an account.
        </p>
      </div>
      <div className="min-w-0 md:col-span-7">
        <Tabs id="profile" label="Profile views" tabs={[
          { label: "Build Story", content: (
            <>
              <div className="mb-4 flex flex-wrap items-baseline justify-between gap-2 border-b border-divider pb-3">
                <strong className="text-lg">{profile.projects[0].name}</strong>
                <span>Logged Human Active Time · <b className="font-mono">{profile.logged}</b></span>
              </div>
              <BuildStory minuteStartMs={Date.UTC(2026, 11, 16, 14, 9)} />
            </>
          ) },
          { label: "Craft Breakdown", content: <Craft /> },
          { label: "GitHub README SVG Card", content: <Embeds /> },
        ].map((tab) => isPublic === true ? tab : {
          label: tab.label,
          content: (
            <div role="status">
              <strong>Profile not found</strong>
              <p className="mt-2 mb-0 text-muted">Public profile and embeds unavailable.</p>
            </div>
          ),
        })} />
      </div>
    </section>
  );
}
