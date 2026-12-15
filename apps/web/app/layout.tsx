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
      <body className="min-h-screen bg-canvas text-ink">{children}</body>
    </html>
  );
}
