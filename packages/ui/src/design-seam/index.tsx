export { activateOnSpace, Badge, RadioGroup } from "./controls";
export { Pip, type PipMood } from "./pip";
export { useWorkbench, WorkbenchSettings } from "./workbench";

const glyphs = {
  logo: "M4 18 12 4h4L8 18H4Zm9 0 4-7h4l-4 7h-4Z",
  source: "m8 6-6 6 6 6m8-12 6 6-6 6m-2-15-4 18",
  mac: "M16 3c-2 0-4 2-4 4 2 0 4-2 4-4ZM12 9c-2 0-3-2-6-1-4 2-3 7 0 11 2 2 4 0 6 0s4 2 6 0l2-4c-4-1-4-5-1-7-3-2-5 1-7 1Z",
  windows: "M3 4h18v16H3zm9 0v16M3 12h18",
  brew: "M4 8h13l-1 9a3 3 0 0 1-3 3H8a3 3 0 0 1-3-3L4 8Zm13 2h2a2 2 0 0 1 0 4h-3M8 3v2m5-2v2",
  shell: "m4 6 6 6-6 6m8 0h8",
  check: "m5 12 4 4L19 6",
  minus: "M5 12h14",
  arrow: "M4 12h15m-6-6 6 6-6 6",
} as const;

export function SymbolIcon({ name }: { name: keyof typeof glyphs }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" className="size-5 shrink-0">
      <path d={glyphs[name]} fill={name === "logo" ? "currentColor" : "none"} stroke="currentColor"
        strokeWidth={name === "logo" ? 0 : 1.5} strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
