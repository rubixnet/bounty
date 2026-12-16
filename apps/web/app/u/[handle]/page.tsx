import type { Metadata } from "next";
import { notFound } from "next/navigation";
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
    <main className="mx-auto max-w-4xl px-4 py-8 sm:px-8">
      <a className="font-bold text-action" href="/">Traction</a>
      <h1 className="mt-4 break-words text-title leading-tight tracking-tight">{profile.handle}</h1>
      <p className="text-md text-muted">Logged Human Active Time</p>
      <p className="text-lg font-bold">{seconds.format(profile.totals.human_active_sec)}</p>
      <WorkProgress progress={profile.progress} />
      <h2 className="mt-6 text-lg font-bold">Shared Projects</h2>
      {profile.projects.length === 0 ? (
        <p className="text-muted">No shared Projects yet.</p>
      ) : (
        <ul className="space-y-2 p-0">
          {profile.projects.map((project, index) => (
            <li key={index} className="flex flex-wrap justify-between gap-2 rounded-lg border border-ink p-4">
              <span className="break-all font-bold">{project.project_name}</span>
              <span>{seconds.format(project.human_active_sec)}</span>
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
      <section className="mt-6 space-y-3 rounded-lg border border-ink p-4">
        <h2 className="m-0 text-lg font-bold">Share profile</h2>
        <label className="block font-bold">
          Profile card URL
          <input className="mt-1 block w-full rounded-lg border border-ink p-2 font-normal" readOnly value={cardUrl} />
        </label>
        <a className="inline-block font-bold text-action" href={cardUrl}>Open profile card</a>
        <label className="block font-bold">
          GitHub README badge Markdown
          <textarea className="mt-1 block w-full rounded-lg border border-ink p-2 font-mono text-sm" readOnly rows={3} value={readme} />
        </label>
      </section>
    </main>
  );
}
