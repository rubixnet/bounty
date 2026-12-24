import { headers } from "next/headers";
import { SymbolIcon, WorkbenchSettings } from "@traction/ui";
import { detectOS, installers } from "./install";
import { Flamegraph } from "./_landing/flamegraph";
import { InstallBar } from "./_landing/install-bar";
import { PrivacyInspector } from "./_landing/privacy-inspector";
import { ProfilePreview } from "./_landing/profile-preview";

const checklist = [
  {
    label: "Counts",
    icon: "check",
    color: "text-verified",
    items: [
      "Writing and editing code by hand",
      "Giving AI specific direction and checking its work",
      "Reading docs, reviewing diffs and testing changes",
    ],
  },
  {
    label: "Doesn’t Count",
    icon: "minus",
    color: "text-muted",
    items: [
      "An agent running while you’re away",
      "Idle time and automated input",
      "Repeated prompts without hands-on progress",
    ],
  },
] as const;

const reviewLinks = [
  ["Timeline evidence", "#review-sample"],
  ["Anomaly pins", "#sample-pin"],
  ["Submission integrity", "/comparison#anti-spoof"],
  ["Hosting cost", "/comparison#cost-proof"],
];

export default async function Landing() {
  const request = await headers();
  const detected = detectOS(request.get("user-agent") ?? "");

  return (
    <div className="hardware-page landing-page public-page tabular-nums">
      <a className="workbench-skip" href="#main-content">Skip to content</a>
      <header className="hardware-shell pt-3">
        <WorkbenchSettings className="landing-rail workbench-material">
          <a href="/" className="inline-flex min-h-11 items-center gap-2 font-bold no-underline">
            <span className="text-signal"><SymbolIcon name="logo" /></span>Traction
          </a>
          <nav aria-label="Main navigation" className="landing-nav gap-x-4 text-sm">
            <a href="#how-it-works">How it works</a>
            <a href="#privacy">Privacy</a>
            <a href="#what-counts">What counts</a>
            <a href="/comparison">Compare trackers</a>
          </nav>
          <a href="/sign-in" className="landing-sign-in inline-flex min-h-11 items-center font-semibold">Sign in</a>
        </WorkbenchSettings>
      </header>

      <main id="main-content">
        <section className="hardware-shell pt-4" id="how-it-works" aria-labelledby="hour-heading">
          <div className="landing-intro mb-3">
            <h1 id="hour-heading" className="hardware-display m-0">Where did the hour go?</h1>
            <p className="m-0 text-sm text-muted">Scrub a sample session. See when you were building, when AI helped and when it ran alone.</p>
          </div>
          <Flamegraph installer={<InstallBar detected={detected} choices={installers()} />} />
          <p className="my-2 flex flex-wrap gap-x-4 text-sm text-muted">
            <span>Reopen your terminal and restart Claude Code or OpenCode. Codex is detected automatically.</span>
            <a href="https://github.com/rubixnet/bounty/blob/527af2a/docs/bounty-ledger.md#native-installation-and-lifecycle">15-second install target</a>
          </p>
        </section>

        <PrivacyInspector />

        <ProfilePreview />
        <p className="hardware-shell mt-3 mb-0 text-sm text-muted">
          This studio previews fictional data. Anyone with the link can see a published profile, and the program’s authorized reviewers receive bundles you submit for review.
        </p>

        <section className="hardware-shell hardware-chapter" aria-labelledby="what-counts">
          <h2 className="hardware-heading mt-0 mb-3" id="what-counts">What counts, and what doesn’t.</h2>
          <p className="mb-4 text-muted">Work by hand or with Claude Code, OpenCode or Codex, even offline. You can submit a reviewed bundle to a program.</p>
          <div className="grid gap-4 md:grid-cols-2">
            {checklist.map(({ label, items, icon, color }) => (
              <div key={label} className="workbench-material px-4 py-3">
                <h3 className="mt-0 mb-2 font-semibold">{label}</h3>
                <ul className="m-0 list-none p-0">
                  {items.map((item) => (
                    <li className="flex items-start gap-2 border-t border-divider py-2 text-sm" key={item}>
                      <span className={color}><SymbolIcon name={icon} /></span>{item}
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </div>

          <nav className="mt-4 flex flex-wrap items-center gap-x-4 border-t border-divider" aria-labelledby="reviewers">
            <h3 id="reviewers" className="m-0 text-sm font-semibold">For reviewers</h3>
            {reviewLinks.map(([label, href]) => (
              <a key={label} href={href} className="inline-flex min-h-11 items-center text-sm">{label}</a>
            ))}
          </nav>
        </section>
      </main>
    </div>
  );
}
