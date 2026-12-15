import type { Metadata } from "next";
import { VisibilityControls } from "./visibility-controls";

export const metadata: Metadata = { title: "Traction — Profile visibility" };
export const dynamic = "force-dynamic";

export default function Visibility() {
  return (
    <main className="mt-4">
      <a className="font-bold text-action" href="/dashboard">← Dashboard</a>
      <h1 className="mt-4 mb-3 text-title leading-tight tracking-tight">Profile visibility</h1>
      <VisibilityControls />
    </main>
  );
}
