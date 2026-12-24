"use client";

import { useRef, useState } from "react";
import { activateOnSpace, RadioGroup, useWorkbench } from "@traction/ui";
import { sampleCardThemes, sampleProof, type SampleCardStyle, type SampleCardTheme } from "@traction/ui/profile-svg";
import { BuildStory } from "../build-story";
import { Switch, Tabs } from "./controls";
import { profile } from "./demo-data";

const labels = ["GitHub README SVG Card", "Build Story", "Craft Breakdown", "Compact Badge"];
const styles = ["overview", "story", "craft", "compact"] as const;

function dataUrl(style: SampleCardStyle, theme: SampleCardTheme) {
  return `data:image/svg+xml,${encodeURIComponent(sampleProof(style, theme, profile))}`;
}

function Markdown({ text, ready }: { text: string; ready: boolean }) {
  const code = useRef<HTMLElement>(null);
  const [feedback, setFeedback] = useState("");

  async function copy() {
    const snippet = code.current;
    if (!snippet) return;
    try {
      await navigator.clipboard.writeText(text);
      if (snippet.isConnected) setFeedback("Markdown copied");
    } catch {
      if (!snippet.isConnected) return;
      snippet.focus();
      const range = document.createRange();
      range.selectNodeContents(snippet);
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
      setFeedback("Markdown selected for copying");
    }
  }

  return (
    <div className="min-w-0">
      {ready && (
        <div className="flex flex-wrap items-center gap-x-3">
          <a href="#studio-markdown" className="inline-flex min-h-11 items-center"
            onKeyDown={activateOnSpace} onClick={(event) => { event.preventDefault(); void copy(); }}>Copy Markdown</a>
          <span role="status" aria-atomic="true" className="text-xs text-muted">{feedback}</span>
        </div>
      )}
      <code ref={code} id="studio-markdown" tabIndex={ready ? -1 : undefined}
        className="studio-markdown block font-mono text-xs leading-relaxed select-all wrap-anywhere">{text}</code>
    </div>
  );
}

function Proof({ theme, style, ready }: { theme: SampleCardTheme; style: SampleCardStyle; ready: boolean }) {
  const svg = dataUrl(style, theme);
  if (style === "overview") return (
    <div className="grid min-w-0 gap-2">
      <div data-theme={theme} className="studio-art grid gap-2">
        <img className="w-full" src={svg} alt={`Sample profile card · Orbit · ${profile.logged} Human Active Time`} />
        <img className="studio-badge" src={dataUrl("compact", theme)} alt={`Sample README badge · ${profile.logged} logged`} />
      </div>
      <p className="m-0 text-muted">Canonical embed template. Find your own card and badge links in <a href="/visibility">profile visibility settings</a>.</p>
      <Markdown ready={ready} text={`[![Traction · Logged Human Active Time](${profile.url}/badge.svg)](${profile.url})`} />
    </div>
  );

  const filename = `traction-${theme}-${style}.svg`;
  return (
    <div className="grid min-w-0 gap-2">
      <div data-theme={theme} className="studio-art">
        <img className={style === "compact" ? "studio-badge" : "w-full"} src={svg} alt={{
          story: "Sample retry trace from 14:08 to 14:10 UTC: failure, file change, retry",
          craft: "Sample Craft Breakdown: 30m human, 21m credited, 42m agent, 4 min verification loops, 3 min rework signals",
          compact: `Sample instrument badge · ${profile.logged} logged`,
        }[style]} />
      </div>
      {style === "story" && <BuildStory minuteStartMs={Date.UTC(2026, 11, 16, 14, 9)} />}
      {style === "craft" && (
        <p className="m-0 text-muted">Owner preview · Verification loops and rework signals are owner-only.</p>
      )}
      <a href={svg} download={filename} className="inline-flex min-h-11 w-fit items-center">Download sample SVG</a>
      <p className="m-0 text-muted">Commit this static sample alongside your README. Downloaded files can’t be revoked.</p>
      <Markdown ready={ready} text={`![Traction sample](./${filename})`} />
    </div>
  );
}

export function ProfilePreview() {
  const { ready, theme } = useWorkbench();
  const [isPublic, setPublic] = useState(true);
  const [style, setStyle] = useState(0);
  const [cardTheme, setCardTheme] = useState<SampleCardTheme>();
  const selectedTheme = cardTheme ?? theme;

  return (
    <section className="hardware-shell pt-8 md:pt-12" aria-labelledby="github-studio">
      <div className="mb-3 flex flex-wrap items-baseline justify-between gap-x-3">
        <h2 id="github-studio" className="hardware-heading m-0">GitHub Card &amp; Profile Studio</h2>
        <span className="hardware-label text-muted">Sample only</span>
      </div>
      <div className="studio-layout workbench-material">
        <div className="studio-tools min-w-0 p-3 sm:p-4">
          <Switch label="Public profile" checked={isPublic} ready={ready} onChange={setPublic}>
            {isPublic ? "Public" : "Private"}
          </Switch>
          {ready && <RadioGroup label="Card Theme" choices={sampleCardThemes} value={selectedTheme} onChange={setCardTheme} />}
        </div>
        <div className="studio-proof min-w-0 p-3 sm:p-4">
          {ready && <h3 className="m-0 text-sm font-semibold">Card Style</h3>}
          <Tabs id="profile" label="Profile views" labels={labels} ready={ready} selected={style} onSelect={setStyle}
            render={index => isPublic ? <Proof key={selectedTheme} ready={ready} theme={selectedTheme} style={styles[index]} /> : (
              <div role="status" aria-atomic="true">
                <strong>Profile not found</strong>
                <p className="mt-1 mb-0 text-muted">Public profile and embeds unavailable.</p>
              </div>
            )} />
        </div>
      </div>
    </section>
  );
}
