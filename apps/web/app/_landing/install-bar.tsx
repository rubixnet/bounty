import { Badge, SymbolIcon } from "@traction/ui";
import { Copy } from "../copy";
import { tag, type detectOS, type installers } from "../install";

type InstallProps = {
  detected: ReturnType<typeof detectOS>;
  choices: ReturnType<typeof installers>;
};

export function InstallBar({ detected, choices }: InstallProps) {
  const [macos, windows, linux, homebrew] = choices;
  return (
    <section
      aria-labelledby="install"
      className="col-span-full min-w-0 border-t border-ink py-4 max-sm:row-start-2"
    >
      <div className="mb-3 flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div className="flex items-center gap-3">
          <h2 id="install" className="m-0 font-sans text-lg font-bold tracking-tight">
            Install Traction
          </h2>
          <Badge>{tag}</Badge>
        </div>
        <div className="text-xs text-muted sm:text-sm">
          <a href="https://github.com/rubixnet/bounty/blob/527af2a/docs/bounty-ledger.md#native-installation-and-lifecycle">
            15-second install target
          </a>{" "}
          · Public internet timing unverified
        </div>
      </div>
      <fieldset className="grid min-w-0 grid-cols-2 border-t border-ink bg-panel sm:grid-cols-4">
        <legend className="sr-only">Choose your operating system or installer</legend>
        {[macos, linux, windows, homebrew].map(({ id, label, icon, hint, command }) => (
          <div key={id} className="contents">
            <input
              className="peer sr-only"
              type="radio"
              name="installer"
              id={id}
              value={id}
              defaultChecked={id === (detected ?? macos.id)}
            />
            <label
              htmlFor={id}
              className="flex min-h-11 min-w-0 cursor-pointer items-center justify-center gap-2 border-r border-b border-divider px-3 py-2 text-sm font-medium transition-colors duration-150 ease-out hover:bg-canvas peer-checked:bg-ink peer-checked:text-panel peer-focus-visible:z-10 peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-action motion-reduce:transition-none"
            >
              <SymbolIcon name={icon} />
              {label}
            </label>
            <div className="order-last col-span-full hidden min-w-0 peer-checked:block">
              <p className="m-0 px-4 py-2 text-xs text-muted sm:text-sm">{hint}</p>
              <div className="flex flex-col items-start gap-4 bg-ink p-4 text-panel sm:flex-row sm:items-center">
                <div className="flex w-full min-w-0 flex-1 gap-3 font-mono">
                  <span aria-hidden="true" className="text-sm text-prompt select-none">
                    {id === "windows" ? ">" : "$"}
                  </span>
                  <code className="min-w-0 bg-transparent p-0 font-mono text-xs leading-relaxed tabular-nums select-all wrap-anywhere sm:text-sm lg:break-all">
                    {command}
                  </code>
                </div>
                <Copy command={command} />
              </div>
            </div>
          </div>
        ))}
      </fieldset>
      <p className="mt-3 mb-0 text-sm leading-normal text-muted">
        Run as your regular user. Reopen your terminal and restart Claude Code or OpenCode.
        Traction detects Codex sessions automatically.
      </p>
    </section>
  );
}
