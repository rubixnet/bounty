import type { Metadata } from "next";
import { tag } from "./install";
import "./globals.css";

export const metadata: Metadata = {
  title: "Traction — Prove the hours you actually built",
  description:
    "Track your work across projects and see your own time separately from AI agent runs.",
};

export default function Layout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" data-theme="carbon">
      <body className="min-h-screen bg-canvas text-ink">
        {children}
        <footer className="site-footer">
          <div className="hardware-shell py-4">
            <dl className="landing-spec m-0 flex-wrap gap-x-6 gap-y-2 border-b border-divider pb-3 font-mono text-xs">
              <div><dt className="text-muted">Release</dt><dd className="m-0 text-ink">{tag}</dd></div>
              <div><dt className="text-muted">Platforms</dt><dd className="m-0 text-ink">macOS · Linux · Windows PCs</dd></div>
              <div><dt className="text-muted">Capture</dt><dd className="m-0 text-ink">Local · works offline</dd></div>
              <div><dt className="text-muted">Resources</dt><dd className="m-0"><a href="/comparison#idle-budget">Idle budget</a></dd></div>
            </dl>
            <nav aria-label="Source and legal" className="flex flex-wrap gap-x-5 gap-y-2 text-sm">
              <a href="https://github.com/rubixnet/bounty">GitHub</a>
              <a id="corresponding-source" href={process.env.TRACTION_SOURCE_URL}>Corresponding source</a>
              <a href="/legal/LICENSE">AGPLv3 license</a>
              <a href="/legal/NOTICE">Third-party notices</a>
              <a href="/legal/web-dependencies.json">Web dependencies</a>
            </nav>
          </div>
        </footer>
      </body>
    </html>
  );
}
