import type { Progress } from "../../progress";

type PublicTotals = {
  human_active_sec: number;
  struggle_credit_sec: number;
  agent_compute_sec: number;
};

type PublicProfile = {
  handle: string;
  profile_url: string;
  projects: ({
    project_name: string;
    verification_loop_minute_start_ms?: number;
  } & PublicTotals)[];
  totals: PublicTotals;
  progress: Progress;
};

export async function readProfile(handle: string): Promise<PublicProfile | null> {
  if (!/^builder-[0-9a-f]{32}$/.test(handle)) return null;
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
  if (response.status === 404) return null;
  if (!response.ok) throw new Error("Public profile unavailable");
  return response.json();
}

export const seconds = new Intl.NumberFormat("en", { style: "unit", unit: "second" });
