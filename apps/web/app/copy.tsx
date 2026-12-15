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
    <div className="flex flex-col gap-1">
      <ArrowButton onClick={copy}>Copy command</ArrowButton>
      <span role="status" className="text-sm empty:hidden">
        {status}
      </span>
    </div>
  );
}
