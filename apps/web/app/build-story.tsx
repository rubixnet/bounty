const utcMinute = new Intl.DateTimeFormat("en", {
  dateStyle: "medium",
  timeStyle: "short",
  timeZone: "UTC",
  hourCycle: "h23",
});

export function BuildStory({ minuteStartMs }: { minuteStartMs: number }) {
  const minute = new Date(minuteStartMs);
  return (
    <div>
      <p className="m-0 font-bold">Retried after a change</p>
      <p className="mt-1 mb-0 text-muted">
        Logged evidence · <time dateTime={minute.toISOString()}>{utcMinute.format(minute)} UTC</time>
      </p>
      <p className="mt-2 mb-0">
        The verification-loop signal indicates a tool failure, a file change, and a result from a retry
        with the same tool. The tool name, bug or test, and retry outcome are unknown.
      </p>
    </div>
  );
}
