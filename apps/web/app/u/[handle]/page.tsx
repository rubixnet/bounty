import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Pip, SymbolIcon, WorkbenchSettings } from "@traction/ui";
import { BuildStory } from "../../build-story";
import { WorkProgress } from "../../progress";
import { readProfile, seconds } from "./profile";

export const metadata: Metadata = { title: "Traction — Public profile" };
export const dynamic = "force-dynamic";

export default async function Profile({ params }: { params: Promise<{ handle: string }> }) {
  const profile = await readProfile((await params).handle);
  if (!profile) notFound();
  const cardUrl = `${profile.profile_url}/card.svg`;
  const badgeUrl = `${profile.profile_url}/badge.svg`;
  const readme = `[![Traction Logged Human Active Time](${badgeUrl})](${profile.profile_url})`;
  return (
    <div className="hardware-page public-page mx-auto max-w-4xl px-4 pb-8 tabular-nums sm:px-8">
      <a className="workbench-skip" href="#main-content">Skip to content</a>
      <header>
        <WorkbenchSettings className="flex flex-wrap items-center justify-between gap-x-4 border-b border-divider py-3 text-sm">
          <a className="flex items-center gap-2 font-semibold no-underline" href="/" aria-label="Traction home">
            <span className="text-signal"><SymbolIcon name="logo" /></span>Traction
          </a>
        </WorkbenchSettings>
      </header>
      <main id="main-content">
        <div className="hardware-chapter">
          <div className="flex flex-wrap items-center justify-between gap-x-4">
            <h1 className="hardware-display m-0 min-w-0 wrap-anywhere">{profile.handle}</h1>
            <Pip caption="Public view" />
          </div>
          <dl className="m-0 mt-4 rounded-xl border border-divider bg-panel p-5">
            <dt className="text-sm text-muted">Logged Human Active Time</dt>
            <dd className="mt-2 text-3xl font-semibold tracking-tighter">{seconds.format(profile.totals.human_active_sec)}</dd>
          </dl>
          <div className="[&_section]:border-divider [&_section]:p-5">
            <WorkProgress progress={profile.progress} />
          </div>
        </div>
        <h2 className="mt-0 mb-3 text-xl font-semibold">Shared Projects</h2>
        {profile.projects.length === 0 ? (
          <p className="text-muted">No shared Projects yet.</p>
        ) : (
          <ul className="m-0 list-none space-y-2 p-0">
            {profile.projects.map((project, index) => (
              <li key={index} className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-2 rounded-lg border border-divider bg-panel p-4">
                <span className="min-w-0 wrap-anywhere font-semibold">{project.project_name}</span>
                <span className="font-mono text-sm text-muted">{seconds.format(project.human_active_sec)}</span>
                {project.verification_loop_minute_start_ms !== undefined && (
                  <section className="mt-2 w-full">
                    <h3 className="mt-0 mb-2 font-bold">Build Stories</h3>
                    <BuildStory minuteStartMs={project.verification_loop_minute_start_ms} />
                  </section>
                )}
              </li>
            ))}
          </ul>
        )}
        <section className="mt-6 space-y-3 rounded-xl border border-divider bg-panel p-5">
          <h2 className="m-0 text-lg font-bold">Share profile</h2>
          <label className="block font-bold">
            Profile card URL
            <input className="mt-1 block w-full rounded-lg border border-divider bg-well p-2 font-mono text-sm font-normal" readOnly value={cardUrl} />
          </label>
          <a className="inline-block font-bold text-action" href={cardUrl}>Open profile card</a>
          <label className="block font-bold">
            GitHub README badge Markdown
            <textarea className="mt-1 block w-full rounded-lg border border-divider bg-well p-2 font-mono text-sm font-normal" readOnly rows={3} value={readme} />
          </label>
        </section>
      </main>
    </div>
  );
}
