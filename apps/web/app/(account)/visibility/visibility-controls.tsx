"use client";

import { useEffect, useState } from "react";

type ProjectSetting = {
  project_id: string;
  project_name: string;
  share_on_profile: boolean;
  has_public_repo: boolean;
  published: boolean;
};

type Settings = {
  handle: string;
  profile_public: boolean;
  projects: ProjectSetting[];
  csrf_token: string;
};

const settingsPath = "/api/owner/visibility";

async function readSettings(signal?: AbortSignal): Promise<Settings> {
  const response = await fetch(settingsPath, { cache: "no-store", signal });
  if (response.status === 401) window.location.replace("/sign-in");
  if (!response.ok) throw new Error("Profile settings unavailable");
  return response.json();
}

export function VisibilityControls() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState("");

  useEffect(() => {
    const request = new AbortController();
    readSettings(request.signal).then(setSettings).catch(() => {
      if (!request.signal.aborted) setMessage("Couldn’t load your settings. Reload the page to try again.");
    });
    return () => request.abort();
  }, []);

  async function save(path: string, preference: { profile_public: boolean } | { share_on_profile: boolean }) {
    if (!settings || saving) return;
    setSaving(true);
    setMessage("");
    try {
      const response = await fetch(path, {
        method: "POST",
        cache: "no-store",
        headers: { "Content-Type": "application/json", "X-CSRF-Token": settings.csrf_token },
        body: JSON.stringify(preference),
      });
      if (response.status === 401) window.location.replace("/sign-in");
      if (!response.ok) throw new Error("Could not save");
      setSettings(await readSettings());
      setMessage("Settings saved.");
    } catch {
      setMessage("Couldn’t confirm your settings. Reload the page to check before trying again.");
    } finally {
      setSaving(false);
    }
  }

  if (!settings) return <p role="status">{message || "Loading your settings…"}</p>;

  return (
    <>
      <fieldset className="space-y-4 p-0" disabled={saving}>
        <legend className="sr-only">Sharing settings</legend>
        <div className="rounded-lg border border-ink p-4">
          <label className="flex items-center gap-2 font-bold">
            <input
              type="checkbox"
              checked={settings.profile_public}
              onChange={(event) => save(settingsPath, { profile_public: event.target.checked })}
            />
            Publish my profile
          </label>
          {settings.profile_public && (
            <a className="mt-2 inline-block font-bold text-action" href={`/u/${settings.handle}`}>
              View public profile
            </a>
          )}
        </div>
        <div>
          <h2 className="mb-2 text-lg font-bold">Project sharing</h2>
          <p className="mt-0 max-w-prose text-muted">
            Shared Projects appear under their public Linked Repo name. Every folder in a merged Project must share
            the same public Linked Repo for its time to appear.
          </p>
          {settings.projects.length === 0 && <p className="text-muted">No tracked Projects yet.</p>}
          <ul className="space-y-2 p-0">
            {settings.projects.map((project) => (
              <li key={project.project_id} className="rounded-lg border border-ink p-4">
                <label className="flex items-center gap-2 font-bold">
                  <input
                    type="checkbox"
                    checked={project.share_on_profile}
                    onChange={(event) => save(
                      `${settingsPath}/projects/${encodeURIComponent(project.project_id)}`,
                      { share_on_profile: event.target.checked },
                    )}
                  />
                  Share {project.project_name}
                </label>
                <p className="mt-2 mb-0 text-muted">
                  {project.published ? "Visible on your profile" :
                    project.has_public_repo ? "Owner-only on your profile" : "Owner-only until linked to a checked public repo"}
                </p>
              </li>
            ))}
          </ul>
        </div>
      </fieldset>
      <p role="status">{message}</p>
    </>
  );
}
