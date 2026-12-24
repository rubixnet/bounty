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
      className="min-w-0 border-t border-divider px-3 pt-2 pb-3 sm:px-4"
    >
      <div className="mb-2 flex items-center gap-3">
        <h2 id="install" className="m-0 text-sm font-semibold tracking-tight">Install Traction</h2>
        <Badge>{tag}</Badge>
      </div>
      <fieldset className="grid min-w-0 grid-cols-2 rounded-lg border border-divider bg-panel sm:grid-cols-4">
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
              className="flex min-h-11 min-w-0 cursor-pointer items-center justify-center gap-2 border-b border-divider px-2 py-2 text-sm font-medium text-muted hover:bg-canvas hover:text-ink peer-checked:bg-ink peer-checked:text-panel peer-focus-visible:z-10 peer-focus-visible:outline-2 peer-focus-visible:-outline-offset-2 peer-focus-visible:outline-action"
            >
              <SymbolIcon name={id === "homebrew" ? "brew" : icon} />
              {label}
            </label>
            <div className="order-last col-span-full hidden min-w-0 peer-checked:block">
              <p className="hardware-label m-0 px-3 pt-2 text-muted">{hint}</p>
              <div className="flex flex-col items-start gap-3 px-3 py-2 sm:flex-row sm:items-center">
                <div className="flex w-full min-w-0 flex-1 gap-3 font-mono">
                  <span aria-hidden="true" className="text-sm text-prompt select-none">
                    {id === "windows" ? ">" : "$"}
                  </span>
                  <code className="installer-command min-w-0 bg-transparent p-0 font-mono text-ink tabular-nums select-all">
                    {command}
                  </code>
                </div>
                <Copy command={command} />
              </div>
            </div>
          </div>
        ))}
      </fieldset>
    </section>
  );
}
