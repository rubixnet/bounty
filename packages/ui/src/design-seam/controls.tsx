"use client";

import { useEffect, useId, type KeyboardEvent, type HTMLAttributes, type ReactNode } from "react";

declare module "react" {
  namespace JSX {
    interface IntrinsicElements {
      "hc-button": HTMLAttributes<HTMLElement> & {
        arrow: boolean;
        variant: string;
        size: string;
        type: string;
      };
      "hc-badge": HTMLAttributes<HTMLElement> & { variant: string };
    }
  }
}

export function ArrowButton({ children, onClick }: { children: ReactNode; onClick: () => void }) {
  useEffect(() => {
    void import("@hackclub/theme/components/button");
  }, []);
  return (
    <hc-button type="button" variant="red" size="sm" arrow onClick={onClick}>
      {children}
    </hc-button>
  );
}

export function Badge({ children }: { children: ReactNode }) {
  useEffect(() => {
    void import("@hackclub/theme/components/badge");
  }, []);
  return <hc-badge variant="soft">{children}</hc-badge>;
}

export function activateOnSpace(event: KeyboardEvent<HTMLAnchorElement>) {
  if (event.key === " ") {
    event.preventDefault();
    if (!event.repeat) event.currentTarget.click();
  }
}

export function RadioGroup<T extends string>({ label, choices, value, onChange }: {
  label: string;
  choices: Readonly<Record<T, string>>;
  value: T;
  onChange: (value: T) => void;
}) {
  const id = useId();
  const values = Object.keys(choices) as T[];
  return (
    <div>
      <div id={id} className="workbench-group-label">{label}</div>
      <div role="radiogroup" aria-labelledby={id} className="workbench-radios">
        {values.map((choice, index) => (
          <span key={choice} role="radio" aria-checked={value === choice}
            tabIndex={value === choice ? 0 : -1}
            onClick={(event) => { onChange(choice); event.currentTarget.focus(); }}
            onKeyDown={(event) => {
              let next = index;
              switch (event.key) {
                case "ArrowUp":
                case "ArrowLeft": next = (index + values.length - 1) % values.length; break;
                case "ArrowDown":
                case "ArrowRight": next = (index + 1) % values.length; break;
                case "Home": next = 0; break;
                case "End": next = values.length - 1; break;
                case "Enter":
                case " ": break;
                default: return;
              }
              event.preventDefault();
              if (next === index && event.repeat) return;
              onChange(values[next]);
              event.currentTarget.parentElement?.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
            }}>
            {choices[choice]}
          </span>
        ))}
      </div>
    </div>
  );
}
