import Icon from "@hackclub/icons";

export { Badge } from "./controls";

const glyphs = {
  logo: "stopwatch-fill",
  source: "github",
  mac: "apple",
  windows: "windows",
  shell: "terminal",
  privacy: "private-fill",
  setup: "bolt",
} as const;

export function SymbolIcon({ name }: { name: keyof typeof glyphs }) {
  return <Icon glyph={glyphs[name]} aria-hidden="true" className="size-6 shrink-0" />;
}
