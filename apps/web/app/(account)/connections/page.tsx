import type { Metadata } from "next";
import { ProjectForms } from "./project-forms";

export const metadata: Metadata = { title: "Traction — Project connections" };
export const dynamic = "force-dynamic";

export default function Connections() {
  return (
    <main className="mt-4">
      <a className="font-bold text-action" href="/dashboard">← Dashboard</a>
      <h1 className="mt-4 mb-3 text-title leading-tight tracking-tight">Project connections</h1>
      <p className="mt-0 mb-6 max-w-prose text-md leading-snug">
        You can link a Project that started without Git. Submitting hours requires a public Linked Repo.
      </p>
      <ProjectForms />
    </main>
  );
}
