import type { Metadata } from "next";
import { Pip, SymbolIcon, WorkbenchSettings } from "@traction/ui";
import { ComparisonProof } from "./proof";
import { trackers } from "./trackers";
import { tradeOffs } from "./trade-offs";

export const metadata: Metadata = {
  title: "Compare time trackers — Traction",
  description: "Compare how Traction and Hack Club trackers record work and what reviewers can verify.",
};

const repo = "https://github.com/rubixnet/bounty";
const idleRun = `${repo}/actions/runs/47615860046`;
const idleRevision = "7195279c00bd9fcc30b6c1a9275786a4da47f336";
const idleSource = `${repo}/blob/${idleRevision}`;
const ledger = `${repo}/blob/e292b012b026d549e8b4bde0d1a199cb00c0a1a4/docs/gate-ledger.md#box-6-idle-rss-under-15-mb-and-cpu-under-1-on-all-3-oses-in-ci`;
const walkthrough = `${repo}/blob/45ec762/docs/walkthrough-step-5.md`;
const heading = "hardware-heading mb-6";
const link = "font-medium underline underline-offset-2 hover:text-action";
const cell = "border-b border-divider px-1 py-3 align-top wrap-anywhere sm:px-3";

const idleResults = [
  {
    os: "Linux",
    runner: "ubuntu-latest · x64 · Xvfb",
    job: "145976626987",
    metric: "VmRSS",
    recorded: "RssAnon",
    daemon: ["10.14", "1.96", "0.017%"],
    tray: ["85.32", "10.80", "0.050%"],
  },
  {
    os: "macOS",
    runner: "macos-latest · arm64",
    job: "145976626960",
    metric: "phys_footprint",
    recorded: "resident_size",
    daemon: ["5.28", "17.88", "0.112%"],
    tray: ["9.17", "43.28", "0.004%"],
  },
  {
    os: "Windows",
    runner: "windows-latest · x64",
    job: "145976626999",
    metric: "WorkingSetSize",
    recorded: "PrivateUsage",
    daemon: ["11.73", "3.94", "0.026%"],
    tray: ["10.90", "1.95", "0.000%"],
  },
];

const contents = [
  ["Tracker evidence", "tracker-features"], ["Trade-offs", "trade-offs"],
  ["Measurements", "matched"], ["Idle budget", "idle-budget"],
  ["Reviewer walkthrough", "reviewer-walkthrough"], ["Test method", "test-method"],
  ["Anti-Spoof", "anti-spoof"], ["Hosting cost", "cost-proof"],
] as const;

export default function Comparison() {
  return (
    <div className="hardware-page hardware-shell public-page comparison-page tabular-nums">
      <a className="workbench-skip" href="#main-content">Skip to content</a>
      <header>
        <WorkbenchSettings className="flex flex-wrap items-center justify-between gap-x-4 border-b border-divider py-3 text-sm">
          <a className="flex items-center gap-2 font-semibold no-underline" href="/" aria-label="Traction home">
            <span className="text-signal"><SymbolIcon name="logo" /></span>Traction
          </a>
          <a className={link} href="/sign-in">Sign in</a>
        </WorkbenchSettings>
      </header>
      <main id="main-content" className="[&>section]:border-t [&>section]:border-divider [&>section]:py-10 md:[&>section]:py-16">
        <div className="hardware-chapter">
          <h1 className="hardware-display mb-5 max-w-5xl text-wrap">Compare time trackers</h1>
          <p className="mb-0 max-w-3xl text-sm leading-normal text-muted md:text-md">
            What each tracker collects, when it starts tracking, and what its records can tell a
            reviewer about work with AI. Sources checked <time dateTime="2026-12-16">December 16, 2026</time>.
          </p>
          <div className="mt-4 flex flex-wrap items-center justify-between gap-x-5">
            <ul className="comparison-legend m-0 flex list-none flex-wrap gap-x-5 gap-y-2 p-0 text-sm text-muted">
              <li>Source observation</li>
              <li>Measured on CI</li>
              <li>Modeled</li>
              <li>Pending</li>
            </ul>
            <Pip caption="Source notes" />
          </div>
          <nav aria-label="Comparison contents" className="mt-3 flex flex-wrap gap-x-5 gap-y-2 border-t border-divider pt-3 text-sm">
            {contents.map(([label, id]) => <a key={id} href={`#${id}`}>{label}</a>)}
          </nav>
        </div>

        <section aria-labelledby="tracker-features">
          <h2 id="tracker-features" className={heading}>Tracking and review evidence</h2>
          <div className="grid gap-4 lg:grid-cols-2">
            {trackers.map(({ name, version, shared, starts, evidence, limitation, sources }) => (
              <article key={name} className="comparison-tracker min-w-0 rounded-xl border border-divider bg-panel p-5 sm:p-6">
                <div>
                  <h3 className="mt-0 mb-1 text-xl font-semibold tracking-tight">{name}</h3>
                  <p className="m-0 text-sm text-muted">{version}</p>
                </div>
                <dl className="contents">
                  {([
                    ["Starts when", starts],
                    ["Data shared", shared],
                    ["What reviewers see", evidence],
                  ] as const).map(([term, facts]) => (
                    <div key={term} className="grid gap-x-4 gap-y-1 border-t border-divider pt-3 sm:grid-cols-4">
                      <dt className="font-semibold">{term}</dt>
                      <dd className="m-0 text-muted sm:col-span-3">
                        <ul className="m-0 list-disc space-y-1 pl-4">
                          {facts.map((fact) => <li key={fact}>{fact}</li>)}
                        </ul>
                      </dd>
                    </div>
                  ))}
                </dl>
                <p className="m-0 border-t border-divider pt-3 text-muted"><strong className="text-ink">Limit. </strong>{limitation}</p>
                <div className="flex flex-wrap gap-x-4 gap-y-2 border-t border-divider pt-3">
                  <span className="hardware-label text-muted">Sources</span>
                  <ul className="m-0 flex list-none flex-wrap gap-x-4 gap-y-2 p-0">
                    {sources.map(({ label, href }) => (
                      <li key={href}><a className={link} href={href}>{label}</a></li>
                    ))}
                  </ul>
                </div>
              </article>
            ))}
          </div>
        </section>

        <section aria-labelledby="trade-offs">
          <h2 id="trade-offs" className={heading}>Verified Architecture &amp; Privacy Trade-offs</h2>
          <p className="mb-5 max-w-3xl text-sm text-muted">
            Source audit <time dateTime="2026-12-21">December 21, 2026</time>. Each observation is scoped to the
            linked revision. Hosted links, release labels and historical program rules document separate contexts.
          </p>
          <div className="grid gap-4 lg:grid-cols-2">
            {tradeOffs.map(({ title, scope, observations }) => (
              <article key={title} className="min-w-0 rounded-xl border border-divider bg-panel p-5 sm:p-6">
                <h3 className="mt-0 mb-1 text-lg font-semibold">{title}</h3>
                <p className="mt-0 mb-4 text-sm text-muted">{scope}</p>
                {observations.map(({ text, sources }) => (
                  <div key={text} className="mt-3 border-t border-divider pt-3">
                    <p className="m-0 text-sm">{text}</p>
                    <ul className="mt-2 mb-0 list-none space-y-1 p-0 font-mono text-xs wrap-anywhere">
                      {sources.map(({ label, href }) => <li key={href}><a href={href}>{label}</a></li>)}
                    </ul>
                  </div>
                ))}
              </article>
            ))}
          </div>
        </section>

        <section aria-labelledby="matched">
          <h2 id="matched" className={heading}>Standardized measurements</h2>
          <p className="mb-4 max-w-3xl text-sm text-muted">
            Unavailable means the cited evidence contains no result under a shared test method.
            That includes RAM on the approximately ten-year-old Windows laptop in the bounty criteria.
          </p>
          <div className="min-w-0 rounded-lg border border-divider bg-panel px-1 sm:px-3">
            <table className="w-full table-fixed text-left text-xs tabular-nums sm:text-sm">
              <thead>
                <tr>
                  <th scope="col" className={cell}>Tracker</th>
                  <th scope="col" className={cell}>Older-laptop RAM</th>
                  <th scope="col" className={cell}>AI struggle accuracy</th>
                  <th scope="col" className={cell}>Reviewer audit time</th>
                </tr>
              </thead>
              <tbody>
                {trackers.map(({ name }) => (
                  <tr key={name}>
                    <th scope="row" className={cell}>{name}</th>
                    <td className={cell}>Unavailable</td>
                    <td className={cell}>Unavailable</td>
                    <td className={cell}>Unavailable</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>

        <section aria-labelledby="idle-budget">
          <h2 id="idle-budget" className={heading}>Traction’s Idle Budget</h2>
          <dl className="mb-5 grid gap-3 sm:grid-cols-3">
            {idleResults.map(({ os, metric, daemon }) => (
              <div key={os} className="rounded-lg border border-divider bg-panel p-4">
                <dt className="font-semibold">{os} daemon</dt>
                <dd className="m-0 mt-1 font-mono text-lg text-verified">{daemon[0]} MiB · {daemon[2]} CPU</dd>
                <dd className="m-0 mt-1 text-sm"><code>{metric}</code></dd>
              </div>
            ))}
          </dl>
          <div className="mb-4 max-w-3xl space-y-3 text-sm text-muted">
            <p>
              December 6, 2026 · Traction daemon and Tray Helper 0.1.0, release builds at{" "}
              <code>{idleRevision.slice(0, 7)}</code> · GitHub-hosted runners. The records identify
              runner labels and architectures. Exact host models, installed RAM and image builds
              are unavailable in the public run metadata.
            </p>
            <ol className="m-0 grid list-none gap-3 p-0 sm:grid-cols-3">
              <li><strong className="block text-ink">Setup</strong> Start in a scratch home with one watched Project, Presence enabled, Visual Proof Mode off and Harness traffic idle.</li>
              <li><strong className="block text-ink">Sample</strong> Let the separate Tray Helper poll. Warm up for 30 seconds, then sample both processes once per second for 60 seconds.</li>
              <li><strong className="block text-ink">Interpret</strong> Divide process CPU time by elapsed wall time. Memory figures are per-process sampled peaks in MiB.</li>
            </ol>
          </div>
          <p id="idle-scroll" className="mb-2 text-xs text-muted sm:hidden">Scroll sideways for all columns.</p>
          <div className="comparison-scroll" tabIndex={0} role="region" aria-labelledby="idle-budget" aria-describedby="idle-scroll">
            <table className="w-full min-w-xl table-fixed bg-panel text-left text-xs tabular-nums sm:text-sm">
              <thead>
                <tr>
                  <th scope="col" className={`${cell} w-1/3`}>Runner</th>
                  <th scope="col" className={cell}>Memory metrics</th>
                  <th scope="col" className={cell}>Daemon</th>
                  <th scope="col" className={cell}>Tray Helper</th>
                </tr>
              </thead>
              <tbody>
                {idleResults.map(({ runner, job, metric, recorded, daemon, tray }) => (
                  <tr key={job}>
                    <th scope="row" className={cell}><a className={link} href={`${idleRun}/job/${job}`}>{runner}</a><br /><span className="font-normal text-muted">Job {job}</span></th>
                    <td className={cell}><code>{metric}</code><br /><code>{recorded}</code><br />CPU</td>
                    <td className={cell}>{daemon[0]} MiB<br />{daemon[1]} MiB<br />{daemon[2]}</td>
                    <td className={cell}>{tray[0]} MiB<br />{tray[1]} MiB<br />{tray[2]}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <div className="mt-4 max-w-3xl space-y-3 text-sm text-muted">
            <p>
              The headless daemon gate requires <strong>&lt;15 MiB</strong> on the first memory metric
              in each row and <strong>&lt;1% CPU</strong>. macOS gates physical
              footprint and records resident memory separately. The tray figures are informational.
              Combined daemon-plus-tray memory is unavailable. Independent peaks can occur at
              different times, and resident memory can include pages shared between processes.
            </p>
            <p>
              Reproduce with the release builds and <code>traction-budget --tray</code> invocation
              from the pinned workflow. Omit <code>--tray</code> for a daemon-only workload. The
              workflow records the platform counters, sampling configuration and results in{" "}
              <code>budget-report.json</code>.
            </p>
            <ul className="flex flex-wrap gap-x-4 gap-y-2">
              <li><a className={link} href={ledger}>Idle Budget ledger</a></li>
              <li><a className={link} href={idleRun}>CI run</a></li>
              <li><a className={link} href="https://docs.github.com/en/actions/reference/runners/github-hosted-runners#standard-github-hosted-runners-for-public-repositories">Hosted runner specs</a></li>
              <li><a className={link} href={`${idleSource}/.github/workflows/ci.yml`}>Pinned workflow</a></li>
              <li><a className={link} href={`${idleSource}/crates/traction-daemon/src/bin/traction-budget.rs`}>Sampling code</a></li>
            </ul>
          </div>
        </section>

        <section aria-labelledby="reviewer-walkthrough">
          <h2 id="reviewer-walkthrough" className={heading}>Traction reviewer walkthrough</h2>
          <div className="grid gap-4 text-sm sm:grid-cols-2">
            <article className="rounded-xl border border-divider bg-panel p-5">
              <h3 className="mt-0 mb-3 text-lg font-semibold">Assisted observation</h3>
              <p className="mb-2 font-semibold">About 60 seconds after extra context</p>
              <p className="text-muted">
                On December 13, 2026, an assisted reviewer saw the scripted Project first and
                correctly identified it from two seeded four-hour Projects. The facilitator recalled
                that the reviewer used file-change frequency and friction.
              </p>
              <p className="text-muted">
                The reviewer’s prior familiarity, hardware, browser version, exact Traction build
                and time from opening the first review URL are unrecorded. The log gives only the
                assisted duration above.
              </p>
              <a className={link} href={walkthrough}>Step 5 walkthrough log</a>
            </article>
            <article className="rounded-xl border border-divider bg-panel p-5">
              <h3 className="mt-0 mb-3 text-lg font-semibold">Qualifying test pending</h3>
              <p className="text-muted">
                Start the clock when a fresh reviewer opens the first randomly ordered review URL.
                Stop on correct identification with an Anomaly Pin or Flamegraph reason, without coaching.
                The under-120-second result is pending in Ticket 30.
              </p>
              <p className="text-muted">The automated check covers pin visibility at first load.</p>
              <a className={link} href={`${repo}/blob/092c30c/crates/traction-server/tests/review_proxy.rs`}>First-load test</a>
            </article>
          </div>
        </section>

        <section aria-labelledby="test-method">
          <h2 id="test-method" className={heading}>How to run a matched comparison</h2>
          <ol className="comparison-method m-0 grid list-decimal gap-4 p-0 text-sm text-muted sm:grid-cols-2 lg:grid-cols-4">
            <li>
              <h3 className="mt-0 mb-2 text-base font-semibold text-ink">Freeze the setup</h3>
              Use the same older Windows laptop and OS image for each tracker. Record the date,
              model, CPU, installed RAM, OS build, tracker and integration versions, browser or
              editor versions, and capture settings. Run one tracker at a time.
            </li>
            <li>
              <h3 className="mt-0 mb-2 text-base font-semibold text-ink">Measure resources</h3>
              Use the same editor, display, Project and workload. Sample a clean editor and
              browser baseline, then repeat with each tracker after a 30-second warm-up.
              Sample once a second for 60 seconds at idle and throughout the active workload.
              On Windows, report private working set across relevant
              processes, including editor or browser overhead above baseline, and record
              standalone daemon and tray readings separately.
            </li>
            <li>
              <h3 className="mt-0 mb-2 text-base font-semibold text-ink">Check credited intervals</h3>
              Replay matched tasks with supervised debugging and tests, manual edits and an
              unattended AI run. Label intervals independently using the observed human actions.
              Compare credited intervals with the reference labels, including missed work and
              incorrectly credited unattended time.
            </li>
            <li>
              <h3 className="mt-0 mb-2 text-base font-semibold text-ink">Time the audit</h3>
              Give unfamiliar reviewers the same two Project workloads in randomized order
              through each tracker’s documented review path. Time from opening the first
              submission to correctly identifying and explaining the scripted one. Record
              incorrect answers, timeouts and absent evidence.
            </li>
          </ol>
        </section>
        <ComparisonProof />
      </main>
    </div>
  );
}
