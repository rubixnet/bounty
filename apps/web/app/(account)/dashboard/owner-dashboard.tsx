"use client";

import { useEffect, useState } from "react";

type Owner = { display_name: string; csrf_token: string };

export function OwnerDashboard() {
  const [owner, setOwner] = useState<Owner | null>(null);
  const [failed, setFailed] = useState(false);
  const [logoutState, setLogoutState] = useState<"idle" | "pending" | "failed">("idle");

  useEffect(() => {
    const request = new AbortController();
    async function readSession() {
      const response = await fetch("/auth/session", {
        cache: "no-store",
        signal: request.signal,
      });
      if (response.status === 401) {
        window.location.replace("/sign-in");
        return;
      }
      if (!response.ok) throw new Error("Session unavailable");
      setOwner(await response.json());
    }
    readSession().catch(() => {
      if (!request.signal.aborted) setFailed(true);
    });
    return () => request.abort();
  }, []);

  async function signOut() {
    if (!owner) return;
    setLogoutState("pending");
    try {
      const response = await fetch("/auth/logout", {
        method: "POST",
        headers: { "X-CSRF-Token": owner.csrf_token },
      });
      if (!response.ok && response.status !== 401) throw new Error("Sign-out failed");
      window.location.replace("/sign-in");
    } catch {
      setLogoutState("failed");
    }
  }

  if (!owner) {
    return (
      <p role="status" className="m-0 text-muted">
        {failed ? "Couldn’t load your account. Reload the page to try again." : "Loading your account…"}
      </p>
    );
  }

  return (
    <div className="flex flex-wrap items-start justify-between gap-4">
      <div>
        <p className="m-0 font-bold">{owner.display_name}</p>
        <p className="mt-2 mb-0 text-muted">
          To add a device, run <code>traction login</code> on it and approve its Pairing code.
        </p>
        <a className="mt-4 inline-block font-bold text-action" href="/connections">
          Project connections
        </a>
        <a className="mt-4 block font-bold text-action" href="/visibility">
          Profile visibility
        </a>
      </div>
      <button
        type="button"
        className="rounded-lg border border-ink px-4 py-2 font-bold hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action disabled:opacity-60"
        disabled={logoutState === "pending"}
        onClick={signOut}
      >
        Sign out
      </button>
      {logoutState === "failed" && <p role="alert">Couldn’t sign out. Try again.</p>}
    </div>
  );
}
