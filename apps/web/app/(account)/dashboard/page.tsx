import type { Metadata } from "next";
import { headers } from "next/headers";
import { notFound } from "next/navigation";
import { WorkbenchSettings } from "@traction/ui";
import { OwnerDashboard, type DashboardData } from "./owner-dashboard";

export const metadata: Metadata = { title: "Traction — Dashboard" };
export const dynamic = "force-dynamic";

async function readDashboard(): Promise<DashboardData> {
  const name = "x-traction-dashboard-render";
  const reference = (await headers()).get(name);
  if (!reference) notFound();

  const port = Number(process.env.TRACTION_AXUM_PORT ?? "8080");
  if (!Number.isInteger(port) || port < 1 || port > 65_535) {
    throw new Error("Invalid Axum loopback port");
  }
  const response = await fetch(`http://127.0.0.1:${port}/api/internal/web/dashboard`, {
    method: "POST",
    headers: { [name]: reference },
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    signal: AbortSignal.timeout(4000),
  });
  if (!response.ok) throw new Error("Dashboard render data unavailable");
  return response.json();
}

export default async function Dashboard() {
  return (
    <main id="main-content" className="hardware-page hardware-dashboard public-page mt-4 tabular-nums">
      <a className="workbench-skip" href="#dashboard-title">Skip to dashboard</a>
      <WorkbenchSettings className="mb-5 flex flex-wrap items-center justify-between gap-x-4 border-b border-divider pb-3">
        <h1 id="dashboard-title" tabIndex={-1} className="hardware-heading m-0">Your dashboard.</h1>
      </WorkbenchSettings>
      <OwnerDashboard initial={await readDashboard()} />
    </main>
  );
}
