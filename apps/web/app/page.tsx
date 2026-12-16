import { headers } from "next/headers";
import { Badge, SymbolIcon } from "@traction/ui";
import { Copy } from "./copy";
import { detectOS, installers, tag } from "./install";
import { Stopwatch } from "./stopwatch";

export default async function Landing() {
  const request = await headers();
  const detected = detectOS(request.get("user-agent") ?? "");
  const choices = installers();

  return (
    <div className="mx-auto max-w-6xl px-4 pb-12 sm:px-8">
      <header className="flex flex-wrap items-center justify-between gap-3 py-6">
        <div className="flex items-center gap-2 text-lg font-bold">
          <span className="rounded-lg bg-accent p-2 text-panel -rotate-6">
            <SymbolIcon name="logo" />
          </span>
          Traction
        </div>
        <nav className="flex items-center gap-4 text-sm font-medium">
          <a className="text-ink no-underline hover:underline" href="/comparison">Compare trackers</a>
          <a className="text-ink no-underline hover:underline" href="/sign-in">Sign in</a>
          <a
            className="flex items-center gap-2 text-ink no-underline hover:underline"
            href="https://github.com/rubixnet/bounty"
          >
            <SymbolIcon name="source" /> GitHub
          </a>
        </nav>
      </header>
      <main>
        <div className="flex items-center justify-between gap-4 py-6">
          <div>
            <h1 className="mb-5 text-title leading-none tracking-tight lg:text-display">
              Track your time.
              <br />
              <span className="text-accent">Keep your flow.</span>
            </h1>
            <p className="m-0 max-w-xl text-md leading-snug text-muted md:text-lg">
              Traction tracks each project automatically and shows your hands-on time separately
              from AI agent runs.
            </p>
          </div>
          <Stopwatch />
        </div>

        <section
          aria-labelledby="install"
          className="rounded-xl border-2 border-ink bg-panel p-4 shadow-offset sm:p-6"
        >
          <div className="mb-4 flex items-center gap-3">
            <h2 id="install" className="m-0 font-sans text-lg font-bold">
              Install Traction
            </h2>
            <Badge>{tag}</Badge>
          </div>
          <fieldset className="flex flex-wrap gap-2">
            <legend className="sr-only">Choose your operating system or installer</legend>
            {choices.map(({ id, label, icon, hint, command }) => (
              <div key={id} className="contents">
                <input
                  className="peer sr-only"
                  type="radio"
                  name="installer"
                  id={id}
                  value={id}
                  defaultChecked={id === (detected ?? choices[0].id)}
                />
                <label
                  htmlFor={id}
                  className="flex grow cursor-pointer items-center justify-center gap-2 rounded-md px-3 py-2 text-sm font-medium hover:bg-canvas peer-checked:bg-ink peer-checked:text-panel peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-action sm:grow-0"
                >
                  <SymbolIcon name={icon} />
                  {label}
                </label>
                <div className="order-last mt-2 hidden w-full min-w-0 peer-checked:block">
                  <p className="mb-2 text-sm text-muted">{hint}</p>
                  <div className="flex flex-col items-start gap-4 rounded-lg bg-ink p-4 text-panel sm:flex-row sm:items-center">
                    <div className="flex min-w-0 flex-1 gap-3 font-mono text-sm leading-relaxed">
                      <span aria-hidden="true" className="select-none text-prompt">
                        {id === "windows" ? ">" : "$"}
                      </span>
                      <code className="min-w-0 bg-transparent p-0 select-all wrap-anywhere">
                        {command}
                      </code>
                    </div>
                    <Copy command={command} />
                  </div>
                </div>
              </div>
            ))}
          </fieldset>
          <p className="mt-4 mb-0 text-sm leading-snug text-muted">
            Run as your regular user. Reopen your terminal and restart Claude Code or OpenCode.
            Traction detects Codex sessions automatically.
          </p>
        </section>

        <div className="mt-8 grid gap-6 sm:grid-cols-2">
          <div className="flex gap-3">
            <span className="shrink-0 text-action">
              <SymbolIcon name="privacy" />
            </span>
            <div>
              <h3 className="mb-1 font-sans text-md font-bold">Starts on your device</h3>
              <p className="m-0 text-sm leading-snug text-muted">
                Work offline. Sync starts only after you approve Pairing. Visual Proof Mode is off
                by default.
              </p>
            </div>
          </div>
          <div className="flex gap-3">
            <span className="shrink-0 text-action">
              <SymbolIcon name="setup" />
            </span>
            <div>
              <h3 className="mb-1 font-sans text-md font-bold">Check your setup</h3>
              <p className="m-0 text-sm leading-snug text-muted">
                Run <code>traction doctor</code> to check the daemon and your tools. Use{" "}
                <code>traction pause</code> to take a break.
              </p>
            </div>
          </div>
        </div>
      </main>
    </div>
  );
}
