import type { Metadata } from "next";

export const metadata: Metadata = { title: "Traction — Sign in" };

export default function SignIn() {
  return (
    <main className="mx-auto mt-8 max-w-lg rounded-xl border-2 border-ink bg-panel p-6 shadow-offset sm:p-8">
      <h1 className="mt-0 mb-3 text-title leading-tight tracking-tight">Sign in to Traction</h1>
      <p className="mb-6 text-md leading-snug text-muted">
        Use your Hack Club account to create a Traction account or open your dashboard.
      </p>
      <a
        className="inline-flex rounded-lg bg-ink px-4 py-3 font-bold text-panel no-underline hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action"
        href="/auth/sign-in"
      >
        Login with Hack Club
      </a>
    </main>
  );
}
