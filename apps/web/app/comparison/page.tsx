import type { Metadata } from "next";
import { trackers } from "./trackers";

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
const heading = "mb-3 font-sans text-lg font-bold";
const link = "font-medium text-action underline underline-offset-2";
const cell = "border-b border-divider px-3 py-2 align-top";

const idleResults = [
  {
    runner: "ubuntu-latest · x64 · Xvfb",
    job: "145976626987",
    metric: "VmRSS",
    recorded: "RssAnon",
    daemon: ["10.14", "1.96", "0.017%"],
    tray: ["85.32", "10.80", "0.050%"],
  },
  {
    runner: "macos-latest · arm64",
    job: "145976626960",
    metric: "phys_footprint",
    recorded: "resident_size",
    daemon: ["5.28", "17.88", "0.112%"],
    tray: ["9.17", "43.28", "0.004%"],
  },
  {
    runner: "windows-latest · x64",
    job: "145976626999",
    metric: "WorkingSetSize",
    recorded: "PrivateUsage",
    daemon: ["11.73", "3.94", "0.026%"],
    tray: ["10.90", "1.95", "0.000%"],
  },
];

export default function Comparison() {
  return (
    <div className="mx-auto max-w-6xl px-4 pb-12 sm:px-8">
      <header className="py-6 text-sm">
        <a className={link} href="/">Traction home</a>
      </header>
      <main className="space-y-8">
        <div>
          <h1 className="mb-4 text-title leading-none tracking-tight">Compare time trackers</h1>
          <p className="max-w-3xl text-md leading-snug text-muted">
            What each tracker collects, when it starts tracking, and what its records can tell a
            reviewer about work with AI. Sources checked <time dateTime="2026-12-16">December 16, 2026</time>.
          </p>
        </div>

        <section aria-labelledby="tracker-features">
          <h2 id="tracker-features" className={heading}>Tracking and review evidence</h2>
          <div className="grid gap-4 md:grid-cols-2">
            {trackers.map(({ name, version, privacy, passive, evidence, sources }) => (
              <article key={name} className="flex flex-col rounded-xl border border-divider bg-panel p-4 sm:p-6">
                <h3 className="mb-1 font-sans text-lg font-bold">{name}</h3>
                <p className="mb-4 text-sm text-muted">{version}</p>
                <dl className="mb-4 space-y-3 text-sm leading-snug">
                  <div>
                    <dt className="font-bold">Privacy</dt>
                    <dd>{privacy}</dd>
                  </div>
                  <div>
                    <dt className="font-bold">Passive tracking</dt>
                    <dd>{passive}</dd>
                  </div>
                  <div>
                    <dt className="font-bold">AI-assisted work and reviewer evidence</dt>
                    <dd>{evidence}</dd>
                  </div>
                </dl>
                <ul className="mt-auto flex flex-wrap gap-x-4 gap-y-2 text-sm">
                  {sources.map(({ label, href }) => (
                    <li key={href}><a className={link} href={href}>{label}</a></li>
                  ))}
                </ul>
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
          <div className="overflow-x-auto rounded-xl border border-divider bg-panel" tabIndex={0} role="region" aria-labelledby="matched">
            <table className="w-full text-left text-sm">
              <thead className="bg-canvas">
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
          <div className="mb-4 max-w-3xl space-y-3 text-sm text-muted">
            <p>
              December 6, 2026 · Traction daemon and Tray Helper 0.1.0, release builds at{" "}
              <code>{idleRevision.slice(0, 7)}</code> · GitHub-hosted runners. The records identify
              runner labels and architectures. Exact host models, installed RAM and image builds
              are unavailable in the public run metadata.
            </p>
            <p>
              The harness starts the daemon in a scratch home, registers one watched Project, and
              leaves Presence enabled, Visual Proof Mode off, and Harness traffic idle. With the
              separate Tray Helper polling the daemon, it warms up for 30 seconds and samples both
              processes once per second for 60 seconds. CPU is process CPU time divided by elapsed
              wall time. Memory figures below are per-process sampled peaks in MiB.
            </p>
          </div>
          <div className="overflow-x-auto rounded-xl border border-divider bg-panel" tabIndex={0} role="region" aria-labelledby="idle-budget">
            <table className="w-full text-left text-sm">
              <thead className="bg-canvas">
                <tr>
                  <th scope="col" className={cell}>Runner</th>
                  <th scope="col" className={cell}>Memory metrics</th>
                  <th scope="col" className={cell}>Daemon</th>
                  <th scope="col" className={cell}>Tray Helper</th>
                </tr>
              </thead>
              <tbody>
                {idleResults.map(({ runner, job, metric, recorded, daemon, tray }) => (
                  <tr key={job}>
                    <th scope="row" className={cell}><a className={link} href={`${idleRun}/job/${job}`}>{runner}</a></th>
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
              The gate applies to the headless daemon process only, using the first memory metric
              in each row (strictly under 15 MiB) and CPU strictly under 1%. macOS gates physical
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
          <div className="max-w-3xl space-y-3 text-sm text-muted">
            <p>
              On December 13, 2026, an assisted reviewer saw the scripted Project first and
              correctly identified it from two seeded four-hour Projects. The facilitator recalled
              that the reviewer used file-change frequency and friction. About 60 seconds after
              extra context is the only duration in the log. The reviewer’s prior familiarity,
              hardware, browser version, exact Traction build, and time from opening the first
              review URL are all unrecorded.
            </p>
            <p>
              The qualifying method starts the clock when a fresh reviewer opens the first
              randomly ordered review URL. It stops on correct identification with an Anomaly
              Pin or Flamegraph reason, without coaching. The under-120-second result is pending
              in Ticket 30. The automated check covers pin visibility at first load.
            </p>
            <ul className="flex flex-wrap gap-x-4 gap-y-2">
              <li><a className={link} href={walkthrough}>Step 5 walkthrough log</a></li>
              <li><a className={link} href={`${repo}/blob/092c30c/crates/traction-server/tests/review_proxy.rs`}>First-load test</a></li>
            </ul>
          </div>
        </section>

        <section aria-labelledby="test-method">
          <h2 id="test-method" className={heading}>How to run a matched comparison</h2>
          <ol className="max-w-3xl list-decimal space-y-3 pl-5 text-sm text-muted">
            <li>
              Use the same older Windows laptop and OS image for each tracker. Record the date,
              model, CPU, installed RAM, OS build, tracker and integration versions, browser or
              editor versions, and capture settings. Run one tracker at a time.
            </li>
            <li>
              Use the same editor, display, Project and workload. Sample a clean editor and
              browser baseline, then repeat with each tracker after a 30-second warm-up.
              Sample once a second for 60 seconds at idle and throughout the active workload.
              On Windows, report private working set across relevant
              processes, including editor or browser overhead above baseline, and record
              standalone daemon and tray readings separately.
            </li>
            <li>
              Replay matched tasks with supervised debugging and tests, manual edits and an
              unattended AI run. Label intervals independently using the observed human actions.
              Compare credited intervals with the reference labels, including missed work and
              incorrectly credited unattended time.
            </li>
            <li>
              Give unfamiliar reviewers the same two Project workloads in randomized order
              through each tracker’s documented review path. Time from opening the first
              submission to correctly identifying and explaining the scripted one. Record
              incorrect answers, timeouts and absent evidence.
            </li>
          </ol>
        </section>
      </main>
    </div>
  );
}
