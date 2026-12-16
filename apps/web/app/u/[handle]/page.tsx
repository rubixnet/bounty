import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { BuildStory } from "../../build-story";
import { WorkProgress, type Progress } from "../../progress";

export const metadata: Metadata = { title: "Traction — Public profile" };
export const dynamic = "force-dynamic";

type PublicTotals = {
  human_active_sec: number;
  struggle_credit_sec: number;
  agent_compute_sec: number;
};

type PublicProfile = {
  handle: string;
  projects: ({
    project_name: string;
    verification_loop_minute_start_ms?: number;
  } & PublicTotals)[];
  totals: PublicTotals;
  progress: Progress;
};

async function readProfile(handle: string): Promise<PublicProfile> {
  if (!/^builder-[0-9a-f]{32}$/.test(handle)) notFound();
  const port = Number(process.env.TRACTION_AXUM_PORT ?? "8080");
  if (!Number.isInteger(port) || port < 1 || port > 65_535) {
    throw new Error("Invalid Axum loopback port");
  }
  const response = await fetch(`http://127.0.0.1:${port}/api/public/profiles/${handle}`, {
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    signal: AbortSignal.timeout(4000),
  });
  if (response.status === 404) notFound();
  if (!response.ok) throw new Error("Public profile unavailable");
  return response.json();
}

const seconds = new Intl.NumberFormat("en", { style: "unit", unit: "second" });

export default async function Profile({ params }: { params: Promise<{ handle: string }> }) {
  const profile = await readProfile((await params).handle);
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
    </main>
  );
}
