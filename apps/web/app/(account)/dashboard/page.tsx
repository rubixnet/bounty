import type { Metadata } from "next";
import { OwnerDashboard } from "./owner-dashboard";

export const metadata: Metadata = { title: "Traction — Dashboard" };
export const dynamic = "force-dynamic";

export default function Dashboard() {
  return (
    <main className="mt-8 rounded-xl border-2 border-ink bg-panel p-6 shadow-offset sm:p-8">
      <h1 className="mt-0 mb-4 text-title leading-tight tracking-tight">Your dashboard</h1>
      <OwnerDashboard />
    </main>
  );
}
