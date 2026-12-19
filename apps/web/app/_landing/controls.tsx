import { useState, type ReactNode } from "react";

const control =
  "inline-flex min-h-11 min-w-0 cursor-pointer items-center justify-center px-3 py-2 text-sm font-medium transition-colors duration-150 ease-out hover:bg-canvas focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action motion-reduce:transition-none";

type Tab = { label: string; content: ReactNode };

export function Tabs({ id, label, tabs, children }: {
  id: string;
  label: string;
  tabs: Tab[];
  children?: ReactNode;
}) {
  const [selected, setSelected] = useState(0);
  return (
    <div className="min-w-0 border-y border-ink bg-panel">
      <div role="tablist" aria-label={label} className="flex flex-wrap border-b border-divider">
        {tabs.map(({ label }, index) => (
          <span
            key={label}
            role="tab"
            id={`${id}-tab-${index}`}
            aria-selected={index === selected}
            aria-controls={`${id}-panel-${index}`}
            tabIndex={index === selected ? 0 : -1}
            className={`${control} grow border-r border-divider text-center last:border-r-0 aria-selected:bg-ink aria-selected:text-panel`}
            onClick={() => setSelected(index)}
            onKeyDown={(event) => {
              let next = index;
              switch (event.key) {
                case "Home": next = 0; break;
                case "End": next = tabs.length - 1; break;
                case "ArrowLeft": next = (index + tabs.length - 1) % tabs.length; break;
                case "ArrowRight": next = (index + 1) % tabs.length; break;
                case "Enter":
                case " ": break;
                default: return;
              }
              event.preventDefault();
              setSelected(next);
              document.getElementById(`${id}-tab-${next}`)?.focus();
            }}
          >
            {label}
          </span>
        ))}
      </div>
      {children}
      {tabs.map(({ label, content }, index) => (
        <div
          key={label}
          role="tabpanel"
          id={`${id}-panel-${index}`}
          aria-labelledby={`${id}-tab-${index}`}
          tabIndex={0}
          hidden={index !== selected}
          className="min-w-0 p-4 text-sm leading-normal sm:p-5"
        >
          {index === selected && content}
        </div>
      ))}
    </div>
  );
}

export function Switch({ label, checked, onChange, children }: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  children: ReactNode;
}) {
  return (
    <span
      role="switch"
      aria-label={label}
      aria-checked={checked}
      tabIndex={0}
      onClick={() => onChange(!checked)}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          if (!event.repeat) onChange(!checked);
        }
      }}
      className={`${control} group gap-3 border border-ink bg-panel aria-checked:bg-ink aria-checked:text-panel`}
    >
      <span aria-hidden="true" className="flex w-8 border border-current p-1 group-aria-checked:justify-end">
        <span className="size-2 bg-current" />
      </span>
      {children}
    </span>
  );
}
