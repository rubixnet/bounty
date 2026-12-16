"use client";

import { useEffect, useState } from "react";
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
    <dl className="m-0 grid grid-cols-1 gap-4 sm:grid-cols-3">
      {clocks.map(([label, key]) => (
        <div key={key}>
          <dt className="text-muted">
            {craft && key === "agent_compute_sec" ? "AI Leverage (Agent Compute Time)" : label}
          </dt>
          <dd className="m-0 text-lg font-bold tabular-nums">{duration(totals[key])}</dd>
        </div>
      ))}
    </dl>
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
        className="rounded-lg border border-ink px-4 py-2 font-bold hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action disabled:opacity-60"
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
  const hasHours = clocks.some(([, key]) => totals[key] > 0);

  return (
    <>
      <div className="mb-6 flex flex-wrap items-start justify-between gap-4">
        <div>
          <p className="m-0 font-bold">{display_name}</p>
          <nav aria-label="Account settings" className="mt-2 flex flex-wrap gap-4">
            <a className="font-bold text-action" href="/connections">Project connections</a>
            <a className="font-bold text-action" href="/visibility">Profile visibility</a>
          </nav>
        </div>
        <SignOut />
      </div>
      <section aria-labelledby="logged-hours" className="rounded-xl border-2 border-ink bg-panel p-6 shadow-offset sm:p-8">
        <div className="mb-4 flex flex-wrap items-baseline justify-between gap-2">
          <h2 id="logged-hours" className="m-0 text-lg font-bold">Logged Hours</h2>
          {status && <p role="status" className="m-0 text-muted">{status}</p>}
        </div>
        <TimeBreakdown totals={totals} />
        {!hasHours && (
          <div className="mt-4 text-muted">
            <p className="mt-0 mb-2 font-bold">No synced work yet.</p>
            <p className="m-0">
              To pair a device, run <code>traction login</code> on it and approve its Pairing code.
              Work recorded offline appears after the device reconnects and syncs.
            </p>
          </div>
        )}
      </section>
      <WorkProgress progress={dashboard.progress} />
      <section aria-labelledby="projects" className="mt-8">
        <h2 id="projects" className="mt-0 mb-4 text-lg font-bold">Projects</h2>
        {projects.length === 0 ? (
          <p className="m-0 text-muted">Projects appear here as your devices sync.</p>
        ) : (
          <ul className="m-0 list-none space-y-3 p-0">
            {projects.map((project) => (
              <li key={project.project_id} className="rounded-lg border border-ink bg-panel p-4">
                <h3 className="mt-0 mb-3 break-words font-bold">{project.project_name}</h3>
                <ProjectCraft project={project} />
              </li>
            ))}
          </ul>
        )}
      </section>
    </>
  );
}
