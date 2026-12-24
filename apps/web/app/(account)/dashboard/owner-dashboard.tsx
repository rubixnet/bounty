"use client";

import { useEffect, useRef, useState } from "react";
import { Pip } from "@traction/ui";
import { BuildStory } from "../../build-story";
import { WorkProgress, type Progress } from "../../progress";

type Totals = {
  human_active_sec: number;
  struggle_credit_sec: number;
  agent_compute_sec: number;
};

type Craft = {
  verification_loop_minute_start_ms: number | null;
  verification_loop_minutes: number;
  rework_signal_minutes: number;
  limited_presence: boolean;
  change_counts_unavailable: boolean;
};

type Project = { project_id: string; project_name: string; craft: Craft } & Totals;

export type DashboardData = {
  display_name: string;
  totals: Totals;
  projects: Project[];
  progress: Progress;
};

const clocks = [
  ["Human Active Time", "human_active_sec"],
  ["Credited Time", "struggle_credit_sec"],
  ["Agent Compute Time", "agent_compute_sec"],
] as const;

function duration(seconds: number) {
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  const remainder = seconds % 60;
  return [
    hours && `${hours}h`,
    minutes && `${minutes}m`,
    (remainder || seconds === 0) && `${remainder}s`,
  ].filter(Boolean).join(" ");
}

function TimeBreakdown({ totals, craft = false }: { totals: Totals; craft?: boolean }) {
  return (
    <dl className="m-0 grid gap-3 sm:grid-cols-3">
      {clocks.map(([label, key]) => (
        <div key={key} className={craft ? "" : "rounded-lg border border-divider bg-canvas p-4 sm:p-5"}>
          <dt className="text-sm text-muted">
            {craft && key === "agent_compute_sec" ? "AI Leverage (Agent Compute Time)" : label}
          </dt>
          <dd className={craft ? "m-0 text-lg font-semibold" : "mt-2 text-3xl font-semibold tracking-tighter sm:text-4xl"}>
            {duration(totals[key])}
          </dd>
        </div>
      ))}
    </dl>
  );
}

const firstRunSteps = [
  ["Install", <>Use the <a href="/#install" className="font-medium underline">command for your OS</a>.</>],
  ["Pair", <>Run <code className="workbench-chip select-all">traction login</code> and approve the code in your browser.</>],
  ["Start coding", <>Open a project. Your hours appear as this device syncs, including work buffered while offline.</>],
] as const;

function FirstRun({ agentOnly }: { agentOnly: boolean }) {
  return (
    <section aria-labelledby="first-run" className="mb-5 rounded-xl border border-divider bg-panel p-5 sm:p-6">
      <h2 id="first-run" className="mt-0 mb-2 min-h-11 pr-32 text-2xl font-semibold tracking-tight">Log your first hour.</h2>
      <p className="mb-4 text-sm text-muted">{agentOnly ? "No hands-on hours synced yet." : "No synced work yet."}</p>
      <ol className="m-0 grid list-decimal gap-3 pl-5 sm:grid-cols-3 sm:gap-6">
        {firstRunSteps.map(([label, instructions]) => (
          <li key={label} className="border-t border-divider pt-3 marker:text-muted">
            <p className="mt-0 mb-1 font-semibold"><strong>{label}</strong>{label === "Pair" && " laptop"}</p>
            <p className="m-0 text-sm text-muted">{instructions}</p>
          </li>
        ))}
      </ol>
      <p className="mt-4 mb-0 border-t border-divider pt-3 text-sm text-muted">
        Still waiting? Run <code className="workbench-chip select-all">traction doctor</code> and check Pairing and last sync.
      </p>
    </section>
  );
}

function WeeklyActivity({ projects }: { projects: Project[] }) {
  const loops = projects.reduce((sum, { craft }) => sum + craft.verification_loop_minutes, 0);
  const rework = projects.reduce((sum, { craft }) => sum + craft.rework_signal_minutes, 0);
  const hasActivity = loops + rework > 0;
  return (
    <section aria-labelledby="weekly-activity" className="mt-6 rounded-xl border border-divider bg-panel p-5 sm:p-6">
      <div className="mb-4 flex flex-wrap items-baseline justify-between gap-2">
        <h2 id="weekly-activity" className="m-0 text-xl font-semibold tracking-tight">Weekly debugging activity</h2>
        <span className="hardware-label text-muted">Latest 7-day window</span>
      </div>
      <div aria-hidden="true" className={`hardware-bar flex overflow-hidden rounded-sm border border-divider ${hasActivity ? "" : "hardware-hatch"}`}>
        <span className="bg-verified" style={{ flexGrow: loops, flexBasis: 0 }} />
        <span className="bg-cobalt" style={{ flexGrow: rework, flexBasis: 0 }} />
      </div>
      <ul className="mt-3 flex flex-wrap gap-x-6 gap-y-2 text-sm text-muted">
        <li className="flex items-center gap-2"><span className="size-2 bg-verified" />{loops} min with a verification loop</li>
        <li className="flex items-center gap-2"><span className="size-2 bg-cobalt" />{rework} min with rework</li>
      </ul>
      <p className="mt-3 mb-0 text-xs text-muted">Counts minutes with evidence per project in the seven days ending at the latest synced minute.</p>
    </section>
  );
}

function ProjectCraft({ project }: { project: Project }) {
  const { craft } = project;
  return (
    <>
      <h4 className="mt-4 mb-2 font-bold">Craft Breakdown</h4>
      <TimeBreakdown totals={project} craft />
      <p className="mt-2 mb-0 text-muted">
        Human Active Time uses the shared 60-second cap across devices and Projects for each UTC minute.
        AI Leverage sums recorded Agent Compute Time across devices and can run alongside Human Active Time.
      </p>
      <h5 className="mt-4 mb-2 font-bold">Debugging and verification</h5>
      <dl className="m-0 grid grid-cols-1 gap-2 sm:grid-cols-2">
        <div>
          <dt className="text-muted">Verification-loop minutes</dt>
          <dd className="m-0 font-bold tabular-nums">{craft.verification_loop_minutes}</dd>
        </div>
        <div>
          <dt className="text-muted">Rework-signal minutes</dt>
          <dd className="m-0 font-bold tabular-nums">{craft.rework_signal_minutes}</dd>
        </div>
      </dl>
      <p className="mt-2 mb-0 text-muted">
        Counts UTC minutes with a signal in the seven days ending at your latest synced minute.
        A minute with both signals counts once as a verification loop.
        Rework means manual changes soon after an agent edit. Either signal can overlap with Agent Compute
        or Human Active Time. The counts show which minutes held evidence and do not measure time spent debugging.
        Unsigned Timeline Marks are excluded.
      </p>
      {craft.limited_presence && (
        <p className="mt-2 mb-0 text-muted">Some minutes have limited or missing presence telemetry.</p>
      )}
      {craft.change_counts_unavailable && (
        <p className="mt-2 mb-0 text-muted">An older Ruleset leaves file-change counts unavailable for some minutes.</p>
      )}
      <h4 className="mt-4 mb-2 font-bold">Build Stories</h4>
      {craft.verification_loop_minute_start_ms === null ? (
        <p className="m-0 text-muted">No verification-loop evidence in this window.</p>
      ) : (
        <BuildStory minuteStartMs={craft.verification_loop_minute_start_ms} />
      )}
    </>
  );
}

function SignOut() {
  const [state, setState] = useState<"idle" | "pending" | "failed">("idle");

  async function signOut() {
    setState("pending");
    try {
      const session = await fetch("/auth/session", { cache: "no-store" });
      if (session.status !== 401) {
        if (!session.ok) throw new Error("Session unavailable");
        const { csrf_token } = await session.json();
        const response = await fetch("/auth/logout", {
          method: "POST",
          headers: { "X-CSRF-Token": csrf_token },
        });
        if (!response.ok && response.status !== 401) throw new Error("Sign-out failed");
      }
      window.location.replace("/sign-in");
    } catch {
      setState("failed");
    }
  }

  return (
    <div>
      <button
        type="button"
        className="rounded-full border border-divider px-4 py-2 text-sm font-medium hover:border-muted focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action disabled:opacity-60"
        disabled={state === "pending"}
        onClick={signOut}
      >
        Sign out
      </button>
      {state === "failed" && <p role="alert">Couldn’t sign out. Try again.</p>}
    </div>
  );
}

export function OwnerDashboard({ initial }: { initial: DashboardData }) {
  const [dashboard, setDashboard] = useState(initial);
  const [status, setStatus] = useState("");
  const loggedHours = useRef<HTMLHeadingElement>(null);

  useEffect(() => {
    let source: EventSource;
    let pending: AbortController | undefined;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let reconnect: ReturnType<typeof setTimeout> | undefined;

    async function refresh() {
      clearTimeout(retry);
      pending?.abort();
      const request = new AbortController();
      pending = request;
      try {
        const response = await fetch("/api/owner/dashboard", {
          cache: "no-store",
          signal: request.signal,
        });
        if (request.signal.aborted) return;
        if (response.status === 401) {
          window.location.replace("/sign-in");
          return;
        }
        if (!response.ok) throw new Error("Dashboard unavailable");
        const latest: DashboardData = await response.json();
        if (!request.signal.aborted) {
          if (latest.totals.human_active_sec > 0 && document.activeElement?.closest('[aria-labelledby="first-run"]')) {
            loggedHours.current?.focus({ preventScroll: true });
          }
          setDashboard(latest);
          setStatus(source.readyState === EventSource.OPEN ? "Live" : "Reconnecting…");
        }
      } catch {
        if (!request.signal.aborted) {
          setStatus("Couldn’t refresh Logged Hours. Retrying…");
          retry = setTimeout(refresh, 3000);
        }
      }
    }

    function connect() {
      source = new EventSource("/api/owner/live");
      source.addEventListener("refresh", refresh);
      source.onerror = () => {
        setStatus("Reconnecting…");
        // EventSource stops retrying when the server refuses the connection.
        if (source.readyState === EventSource.CLOSED) {
          void refresh();
          reconnect = setTimeout(connect, 3000);
        }
      };
    }
    connect();

    return () => {
      source.close();
      pending?.abort();
      clearTimeout(retry);
      clearTimeout(reconnect);
    };
  }, []);

  const { display_name, totals, projects } = dashboard;
  const needsSetup = totals.human_active_sec === 0;

  return (
    <>
      <div className="mb-6 flex flex-wrap items-start justify-between gap-4">
        <div>
          <p className="m-0 font-semibold wrap-anywhere">{display_name}</p>
          <nav aria-label="Account settings" className="mt-2 flex flex-wrap gap-4">
            <a className="text-sm text-muted hover:text-ink" href="/connections">Project connections</a>
            <a className="text-sm text-muted hover:text-ink" href="/visibility">Profile visibility</a>
          </nav>
        </div>
        <SignOut />
      </div>
      <div className="relative">
        <div className="pointer-events-none absolute top-3 right-5 [&>.pip]:w-auto">
          <Pip caption={needsSetup ? "Setup guide" : "Synced work"} />
        </div>
        {needsSetup && <FirstRun agentOnly={totals.agent_compute_sec > 0} />}
        <section aria-labelledby="logged-hours" className="rounded-xl border border-divider bg-panel p-5 sm:p-6">
          <div className={`mb-4 flex flex-wrap items-baseline gap-x-4 gap-y-2 ${needsSetup ? "" : "min-h-11 pr-32"}`}>
            <h2 ref={loggedHours} id="logged-hours" tabIndex={-1} className="m-0 text-xl font-semibold tracking-tight">Logged Hours</h2>
            {status && <p role="status" className={`m-0 text-sm ${status === "Live" ? "text-verified" : "text-muted"}`}>{status}</p>}
          </div>
          <TimeBreakdown totals={totals} />
        </section>
      </div>
      <WeeklyActivity projects={projects} />
      <div className="[&_section]:border-divider [&_section]:p-5">
        <WorkProgress progress={dashboard.progress} />
      </div>
      <section aria-labelledby="projects" className="mt-8">
        <h2 id="projects" className="mt-0 mb-4 text-xl font-semibold tracking-tight">Projects</h2>
        {projects.length === 0 ? (
          <p className="m-0 text-muted">Projects appear here as your devices sync.</p>
        ) : (
          <ul className="m-0 list-none space-y-3 p-0">
            {projects.map((project) => (
              <li key={project.project_id} className="rounded-xl border border-divider bg-panel p-5 sm:p-6">
                <h3 className="mt-0 mb-3 text-lg font-semibold wrap-anywhere">{project.project_name}</h3>
                <ProjectCraft project={project} />
              </li>
            ))}
          </ul>
        )}
      </section>
    </>
  );
}
