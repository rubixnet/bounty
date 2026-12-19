const docs = "https://github.com/rubixnet/bounty/blob/527af2a/docs";

export function HarnessStrip() {
  return (
    <ul
      aria-label="Integrations"
      className="flex flex-wrap items-center justify-between gap-y-3 border-y border-ink py-3 text-sm font-bold"
    >
      {["Claude Code", "Codex", "OpenCode"].map((name) => (
        <li key={name} className="grow border-divider px-3 text-center first:pl-0 sm:border-r">
          <span className="sr-only">Native Harness · </span>{name}
        </li>
      ))}
      <li className="grow border-divider px-3 text-center sm:border-r">
        <a href={`${docs}/t3-attribution.md`}>T3 Code</a>{" "}
        <span className="text-xs font-normal text-muted">Provenance</span>
      </li>
      <li className="grow px-3 text-center sm:pr-0">
        <a className="font-mono" href={`${docs}/open-ingestion.md`}>traction ingest</a>{" "}
        <span className="text-xs font-normal text-muted">Community</span>
      </li>
    </ul>
  );
}
