const repo = "https://github.com/rubixnet/bounty";
const source = `${repo}/blob/527af2a`;
const heading = "hardware-heading mb-6";
const label = "hardware-label";
const cell = "border-b border-divider py-3 pr-3";
const attacks = [
  ["Synthetic HID jiggler", "Linux X11 injected-input fixture", "synthetic_hid", "Red in the X11 fixture", 2],
  ["Scripted OpenCode loop", "Zero Human Active Time, zero Credited Time, long stretch with no changes", "zero_change_stretch", "Yellow", 1],
  ["Static or blank Frames", "Repeated decoded pixels or near-uniform sampled Frames", "static_frames", "Yellow", 3],
] as const;

function AttackEvidence() {
  return (
    <>
      <p id="anti-spoof-scroll" className="mb-2 text-xs text-muted sm:hidden">Scroll sideways for all columns.</p>
      <div className="comparison-scroll" tabIndex={0} role="region" aria-label="Fixture results" aria-describedby="anti-spoof-scroll">
        <table className="w-full min-w-xl table-fixed bg-panel text-left text-sm leading-normal">
          <thead className={label}>
            <tr>
              <th scope="col" className={`${cell} w-1/4`}>Attack</th>
              <th scope="col" className={`${cell} w-1/3`}>Recorded evidence</th>
              <th scope="col" className={`${cell} w-1/4`}>Finding</th>
              <th scope="col" className={cell}>Result</th>
            </tr>
          </thead>
          <tbody>
            {attacks.map(([name, evidence, finding, result, test]) => (
              <tr key={name} className="border-b border-divider align-top">
                <th scope="row" className="pr-3 py-3">
                  <a href={`${source}/crates/traction-server/tests/redteam_attack${test}.rs`}>{name}</a>
                </th>
                <td className="pr-3 py-3">{evidence}</td>
                <td className="pr-3 font-mono text-xs wrap-anywhere py-3">{finding}</td>
                <td className="font-bold py-3">{result}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <ul className="space-y-2 border-b border-divider py-3 text-sm leading-normal text-muted">
        <li>
          macOS and Windows reduced telemetry cannot reliably establish injection. Their jiggler fixtures
          receive zero Credited Time and a Zero-Change Stretch finding.
        </li>
        <li>In the scripted-loop fixture, each 150-second turn outlasted the presence window and left time unverified.</li>
        <li>Comparing decoded pixels exposed frozen or blank Frames even when the signed chain was valid. Findings guide human review.</li>
      </ul>
    </>
  );
}

function AttackSources() {
  return (
    <div className="mt-4 flex flex-wrap gap-x-5 gap-y-2 text-sm">
      <a href={`${source}/docs/redteam-step-5.md`}>Step 5 red-team report</a>
      <a href={`${source}/crates/traction-daemon/tests/redteam_attack2.rs`}>X11 sensor test</a>
      <a href={`${source}/crates/traction-daemon/tests/redteam_attack1.rs`}>OpenCode loop test</a>
      <a href={`${repo}/actions/runs/47615860046`}>December 6 CI run</a>
    </div>
  );
}

function BudgetBar({ used }: { used: number }) {
  return (
    <div className="flex flex-col items-end gap-2">
      {used.toFixed(2)}%
      <svg aria-hidden="true" viewBox="0 0 102 8" preserveAspectRatio="none" className="h-4 w-full">
        <rect y="2" width="100" height="4" className="fill-divider" />
        <rect y="2" width={used} height="4" className="fill-verified" />
        <path d="M100 0v8" className="stroke-ink" />
      </svg>
    </div>
  );
}

function CostEvidence() {
  return (
    <div className="grid gap-6 md:grid-cols-12">
      <div className="min-w-0 text-sm leading-normal md:col-span-5 md:text-md">
        <p>15,488 MAU · 109,759 logged hours/month</p>
        <dl className="mb-4 grid grid-cols-2 gap-2">
          {[
            ["Normal load", "$277.99"],
            ["Peak load", "$372.99"],
          ].map(([label, cost]) => (
            <div key={label} className="min-w-0 rounded-lg border border-divider bg-panel p-3 sm:p-4">
              <dt className="hardware-label mb-2 text-muted">{label}</dt>
              <dd className="m-0 text-lg font-semibold tracking-tight sm:text-xl">{cost}<span className="inline-block text-xs font-normal text-muted">/mo</span></dd>
            </div>
          ))}
        </dl>
        <p className="mb-0 text-sm text-muted">
          This model estimates a monthly allocation. Includes the R2 reserve and one AX42-1 in Falkenstein. Pricing checked December 16, 2026. Production capacity,
          billing controls and deployment verification remain pending.
        </p>
      </div>
      <div className="min-w-0 md:col-span-7">
        <table className="w-full overflow-hidden rounded-lg bg-panel text-right text-xs tabular-nums sm:text-sm">
          <thead className={label}>
            <tr className="border-y border-divider">
              <th scope="col" className="py-3 pl-2 text-left">Monthly budget</th>
              <th scope="col" className="w-1/4 pr-2">Normal</th>
              <th scope="col" className="w-1/4 pr-2">Peak</th>
            </tr>
          </thead>
          <tbody>
            {[
              ["Offered ingest load", "200 req/s", "765 req/s"],
              ["Modeled monthly allocation", "$277.99", "$372.99"],
              ["Ceiling", "$300.00", "$500.00"],
              ["Remaining headroom", "$22.01", "$127.01"],
            ].map(([measure, normal, peak]) => (
              <tr key={measure} className="border-b border-divider">
                <th scope="row" className="py-3 pl-2 text-left">{measure}</th>
                <td className="pr-2 font-mono">{normal}</td>
                <td className="pr-2 font-mono">{peak}</td>
              </tr>
            ))}
            <tr className="border-b border-divider font-mono">
              <th scope="row" className="pl-2 text-left font-sans">Budget used</th>
              <td className="py-3 pr-2"><BudgetBar used={92.66} /></td>
              <td className="py-3 pr-2"><BudgetBar used={74.60} /></td>
            </tr>
          </tbody>
        </table>
      </div>
      <div className="col-span-full min-w-0 text-sm leading-normal text-muted">
        <p className="mb-2">
          On a GitHub Actions AMD EPYC 9V45 runner, revision b36683a passed four load stages with
          Postgres 17 and a 32-connection pool. Ingest p95 was 6.369 ms at 200 offered requests/s
          and 21.647 ms at 765. The test used loopback storage. An earlier peak run with a smaller
          pool on different hardware failed the latency target.
        </p>
        <div className="flex flex-wrap gap-x-5 gap-y-2">
          <a href={`${source}/docs/step-6-cost.md#production-billing-requirements`}>Cost calculation</a>
          <a href={`${source}/docs/mixed-load.md#workload`}>Mixed-load method</a>
          <a href={`${repo}/actions/runs/49804176530`}>Passing load run</a>
        </div>
      </div>
    </div>
  );
}

export function ComparisonProof() {
  return (
    <>
      <section aria-labelledby="anti-spoof">
        <h2 id="anti-spoof" className={heading}>Anti-Spoof evidence</h2>
        <AttackEvidence />
        <AttackSources />
      </section>
      <section aria-labelledby="cost-proof">
        <h2 id="cost-proof" className={heading}>Modeled all-in hosting cost</h2>
        <CostEvidence />
      </section>
    </>
  );
}
