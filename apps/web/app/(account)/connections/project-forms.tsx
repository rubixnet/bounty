"use client";

import { SymbolIcon } from "@traction/ui";
import { useEffect, useState, type FormEvent } from "react";

type Project = {
  project_id: string;
  project_name: string;
  root_path: string;
  human_active_sec: number;
  repos: { name: string; private: boolean }[];
};
type Connections = { projects: Project[]; csrf_token: string };

const messages = new Map([
  ["linked", "GitHub repository linked."],
  ["pending", "Repository linked. Commit history is still pending."],
  ["access", "Check the repository name, your push access and the GitHub App installation, then try again."],
  ["cancelled", "GitHub authorization cancelled. You can start again."],
  ["expired", "This link request is invalid or expired. Start again in this browser."],
  ["failed", "GitHub linking failed. Try again."],
  ["merged", "Projects merged. Both folders’ history is included."],
  ["bad_repo", "Enter a GitHub repository in the form owner/name."],
  ["github_not_configured", "GitHub linking is unavailable on this server."],
  ["already_merged", "This Project has already been merged. Reload to see your Projects."],
  ["same_project", "Choose two different Projects."],
]);

const panel = "rounded-xl border-2 border-ink bg-panel p-5 shadow-offset sm:p-6";
const field = "w-full min-w-0 rounded-lg border border-ink bg-panel px-3 py-2 font-normal focus:outline-action";
const button = "inline-flex shrink-0 items-center justify-center gap-2 rounded-lg bg-ink px-4 py-2 font-bold text-panel hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action disabled:opacity-60";

function projectLabel(project: Project) {
  return `${project.project_name} · ${project.project_id.slice(0, 12)} · ${project.root_path}`;
}

export function ProjectForms() {
  const [data, setData] = useState<Connections>();
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [duplicate, setDuplicate] = useState("");

  useEffect(() => {
    const request = new AbortController();
    async function load() {
      const reply = await fetch("/api/owner/projects", { cache: "no-store", signal: request.signal });
      if (reply.status === 401) return window.location.replace("/sign-in");
      if (!reply.ok) throw new Error();
      setData(await reply.json());
      const result = new URLSearchParams(window.location.search).get("result");
      if (result) {
        setMessage(messages.get(result) ?? "");
        window.history.replaceState(window.history.state, "", "/connections");
      }
    }
    load().catch(() => {
      if (!request.signal.aborted) setMessage("Couldn’t load your Projects. Reload to try again.");
    });
    return () => request.abort();
  }, []);

  async function submit(event: FormEvent<HTMLFormElement>, projectId?: string) {
    event.preventDefault();
    if (!data || busy) return;
    const form = new FormData(event.currentTarget);
    setBusy(true);
    setMessage("");
    try {
      const path = projectId ? "github/link" : "projects/merge";
      const body = projectId
        ? { project_id: projectId, repo: String(form.get("repo")).trim() }
        : { from_id: duplicate, to_id: form.get("to_id") };
      const reply = await fetch(`/api/owner/${path}`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-CSRF-Token": data.csrf_token },
        body: JSON.stringify(body),
      });
      if (reply.status === 401) return window.location.replace("/sign-in");
      const result = await reply.json();
      if (reply.ok) {
        if (projectId) window.location.assign(result.authorize_url);
        else window.location.replace("/connections?result=merged");
        return;
      }
      setMessage(messages.get(result.error) ?? "Couldn’t save this change. Reload and try again.");
    } catch {
      setMessage("Lost contact with Traction. Reload to check your connections.");
    }
    setBusy(false);
  }

  if (!data) return <p role="status">{message || "Loading Projects…"}</p>;
  if (!data.projects.length) {
    return <p className={panel}>No synced Projects yet. Pair a device and work in a folder to see it here.</p>;
  }

  return (
    <div className="grid min-w-0 grid-cols-1 gap-6">
      {message && <p role="status" className="m-0 rounded-lg bg-panel p-4 font-bold">{message}</p>}
      <section className={panel}>
        <h2 className="mt-0 mb-2 flex items-center gap-2 text-xl"><SymbolIcon name="source" /> GitHub</h2>
        <p className="m-0 text-muted">
          Install the Traction GitHub App on a repository you can push to, then authorize the link.
        </p>
        {data.projects.map((project) => (
          <article key={project.project_id} className="mt-5 border-t border-divider pt-5">
            <h3 className="m-0 wrap-anywhere text-lg">{project.project_name}</h3>
            <p className="my-1 wrap-anywhere text-sm text-muted">
              {project.root_path} · {project.project_id.slice(0, 12)}
            </p>
            <p className="my-2">
              Logged Human Active Time · {Math.floor(project.human_active_sec / 60)}m {project.human_active_sec % 60}s
            </p>
            {project.repos.length === 0 ? <p className="my-2 text-muted">Unlinked</p> :
              project.repos.map((repo, index) => (
                <p key={index} className="my-2 wrap-anywhere">
                  <strong>{repo.name}</strong> · {repo.private ? "Private" : "Public"} at last check
                </p>
              ))}
            <form className="mt-3 flex flex-col gap-3 sm:flex-row sm:items-end"
              onSubmit={(event) => submit(event, project.project_id)}>
              <label className="min-w-0 flex-1 font-bold">
                <span className="mb-1 block">GitHub repository</span>
                <input className={field} name="repo" placeholder="owner/name" required maxLength={201}
                  autoComplete="off" spellCheck={false} />
              </label>
              <button className={button} disabled={busy}>
                {project.repos.length ? "Relink with GitHub" : "Link with GitHub"}
              </button>
            </form>
          </article>
        ))}
      </section>
      {data.projects.length > 1 && (
        <section className={panel}>
          <h2 className="mt-0 mb-2 text-xl">Merge duplicate Projects</h2>
          <p className="mt-0 text-muted">
            Keep one Project with the history of both folders. Overlapping Human Active Time counts once.
          </p>
          <form className="grid grid-cols-1 gap-4" onSubmit={(event) => submit(event)}>
            <label className="font-bold">
              Merge this duplicate
              <select className={field} required value={duplicate} onChange={(event) => setDuplicate(event.target.value)}>
                <option value="">Choose a Project</option>
                {data.projects.map((p) => <option key={p.project_id} value={p.project_id}>{projectLabel(p)}</option>)}
              </select>
            </label>
            <label className="font-bold">
              Into this Project
              <select key={duplicate} name="to_id" className={field} required defaultValue="">
                <option value="">Choose which Project to keep</option>
                {data.projects.filter((p) => p.project_id !== duplicate).map((p) => (
                  <option key={p.project_id} value={p.project_id}>{projectLabel(p)}</option>
                ))}
              </select>
            </label>
            <button className={`${button} justify-self-start`} disabled={busy}>Merge Projects</button>
          </form>
        </section>
      )}
    </div>
  );
}
