import type { Metadata } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "Traction — Install",
  description:
    "Track your work across projects and see your own time separately from AI agent runs.",
};

export default function Layout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" data-theme="light">
      <body className="min-h-screen bg-canvas text-ink">
        {children}
        <footer className="mx-auto flex max-w-6xl flex-wrap gap-4 px-4 py-6 text-sm sm:gap-8 sm:px-8">
          <a id="corresponding-source" href={process.env.TRACTION_SOURCE_URL}>Corresponding source</a>
          <a href="/legal/LICENSE">AGPLv3 license</a>
          <a href="/legal/NOTICE">Third-party notices</a>
        </footer>
      </body>
    </html>
  );
}
