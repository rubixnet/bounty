import { SymbolIcon } from "@traction/ui";
import type { ReactNode } from "react";

export default function AccountLayout({ children }: { children: ReactNode }) {
  return (
    <div className="mx-auto max-w-4xl px-4 pb-12 sm:px-8">
      <header className="py-6">
        <a className="inline-flex items-center gap-2 text-lg font-bold no-underline" href="/">
          <span className="rounded-lg bg-accent p-2 text-panel -rotate-6">
            <SymbolIcon name="logo" />
          </span>
          Traction
        </a>
      </header>
      {children}
    </div>
  );
}
