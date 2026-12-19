"use client";

import { useEffect, useState } from "react";
import { ArrowButton } from "@traction/ui/controls";

export function Copy({ command }: { command: string }) {
  const [status, setStatus] = useState("");

  useEffect(() => {
    if (!status) return;
    const timer = setTimeout(() => setStatus(""), 3000);
    return () => clearTimeout(timer);
  }, [status]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setStatus("Copied!");
    } catch {
      setStatus("Select and copy the command manually.");
    }
  }

  return (
    <div className="flex min-w-0 flex-col gap-1 sm:max-w-xs sm:shrink-0">
      <ArrowButton onClick={copy}>Copy command</ArrowButton>
      <span role="status" className="text-xs leading-normal empty:hidden">
        {status}
      </span>
    </div>
  );
}
