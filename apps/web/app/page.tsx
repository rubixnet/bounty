import { headers } from "next/headers";
import { SymbolIcon } from "@traction/ui";
import { detectOS, installers } from "./install";
import { Flamegraph } from "./_landing/flamegraph";
import { HarnessStrip } from "./_landing/harness-strip";
import { InstallBar } from "./_landing/install-bar";
import { PrivacyInspector } from "./_landing/privacy-inspector";
import { ProfilePreview } from "./_landing/profile-preview";
import { Proof } from "./_landing/proof";

export default async function Landing() {
  const request = await headers();
  const detected = detectOS(request.get("user-agent") ?? "");
  const choices = installers();

  return (
    <div className="public-page mx-auto max-w-6xl px-4 font-sans tabular-nums sm:px-8">
      <header className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2 border-b border-ink py-4">
        <div className="flex items-center gap-2 text-lg font-bold tracking-tight uppercase">
          <span className="text-action"><SymbolIcon name="logo" /></span>
          Traction
        </div>
        <nav className="flex flex-wrap items-center gap-x-3 gap-y-2 text-sm font-medium sm:gap-x-6">
          <a href="/comparison">Compare trackers</a>
          <a href="/sign-in">Sign in</a>
          <a className="flex items-center gap-1" href="https://github.com/rubixnet/bounty">
            <SymbolIcon name="source" /> GitHub
          </a>
        </nav>
      </header>
      <main>
        <div className="grid items-center gap-x-6 lg:grid-cols-12 xl:gap-x-8">
          <div className="@container min-w-0 py-6 lg:col-span-5">
            <h1 className="landing-headline mb-4 font-sans text-title leading-none font-bold tracking-tight lg:text-display">
              Track your time.<br />
              <span className="text-action">Keep your flow.</span>
            </h1>
            <p className="m-0 max-w-xl text-sm leading-normal text-muted md:text-md">
              Traction tracks each project automatically and shows your hands-on time separately
              from AI agent runs.
            </p>
          </div>
          <Flamegraph />
          <InstallBar detected={detected} choices={choices} />
        </div>
        <HarnessStrip />
        <div className="grid gap-5 py-6 sm:grid-cols-2 md:gap-8">
          <div className="flex min-w-0 gap-3">
            <span className="shrink-0 text-action"><SymbolIcon name="privacy" /></span>
            <div className="min-w-0">
              <h3 className="mb-1 font-sans text-md font-bold">Starts on your device</h3>
              <p className="m-0 text-sm leading-normal text-muted">
                Work offline. Sync starts only after you approve Pairing. Visual Proof Mode is off
                by default.
              </p>
            </div>
          </div>
          <div className="flex min-w-0 gap-3">
            <span className="shrink-0 text-action"><SymbolIcon name="setup" /></span>
            <div className="min-w-0">
              <h3 className="mb-1 font-sans text-md font-bold">Check your setup</h3>
              <p className="m-0 text-sm leading-normal text-muted">
                Run <code>traction doctor</code> to check the daemon and your tools. Use{" "}
                <code>traction pause</code> to take a break.
              </p>
            </div>
          </div>
        </div>
        <PrivacyInspector />
        <ProfilePreview />
        <Proof />
      </main>
    </div>
  );
}
