import { type ReactNode } from "react";

const control =
  "inline-flex min-h-11 min-w-0 items-center px-3 py-2 text-sm font-medium focus-visible:z-10";

export function Tabs({ id, label, labels, selected, onSelect, render, ready }: {
  id: string;
  label: string;
  labels: readonly string[];
  selected: number;
  onSelect: (index: number) => void;
  render: (index: number) => ReactNode;
  ready: boolean;
}) {
  return (
    <div className="min-w-0">
      {ready && (
        <div role="tablist" aria-label={label} className="flex flex-wrap gap-1 border-b border-divider">
          {labels.map((name, index) => (
            <span
              key={name}
              role="tab"
              id={`${id}-tab-${index}`}
              aria-selected={index === selected}
              aria-controls={`${id}-panel-${index}`}
              tabIndex={index === selected ? 0 : -1}
              className={`${control} cursor-pointer grow justify-center border-b-2 border-transparent text-center text-muted hover:text-ink aria-selected:border-action aria-selected:text-ink`}
              onClick={(event) => {
                onSelect(index);
                event.currentTarget.focus();
              }}
              onKeyDown={(event) => {
                let next = index;
                switch (event.key) {
                  case "Home": next = 0; break;
                  case "End": next = labels.length - 1; break;
                  case "ArrowLeft": next = (index + labels.length - 1) % labels.length; break;
                  case "ArrowRight": next = (index + 1) % labels.length; break;
                  case "Enter":
                  case " ": break;
                  default: return;
                }
                event.preventDefault();
                onSelect(next);
                document.getElementById(`${id}-tab-${next}`)?.focus();
              }}
            >{name}</span>
          ))}
        </div>
      )}
      {labels.map((name, index) => (
        <div
          key={name}
          role={ready ? "tabpanel" : undefined}
          id={`${id}-panel-${index}`}
          aria-labelledby={ready ? `${id}-tab-${index}` : undefined}
          tabIndex={ready ? 0 : undefined}
          hidden={index !== selected}
          className="min-w-0 pt-3 text-sm leading-normal"
        >
          {index === selected && render(index)}
        </div>
      ))}
    </div>
  );
}

export function Switch({ label, checked, onChange, children, ready, tile = false }: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  children: ReactNode;
  ready: boolean;
  tile?: boolean;
}) {
  return (
    <span
      role={ready ? "switch" : undefined}
      aria-label={ready ? label : undefined}
      aria-checked={ready ? checked : undefined}
      tabIndex={ready ? 0 : undefined}
      onClick={ready ? (event) => {
        onChange(!checked);
        event.currentTarget.focus();
      } : undefined}
      onKeyDown={ready ? (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          if (!event.repeat) onChange(!checked);
        }
      } : undefined}
      className={tile ? "frame-switch" :
        `${control} group gap-2 rounded-lg border border-divider bg-panel ${ready ? "cursor-pointer hover:bg-raised" : ""}`}
    >
      {!tile && (
        <span aria-hidden="true" className="landing-toggle" data-checked={checked}><span /></span>
      )}
      {children}
    </span>
  );
}
