"use client";

import { useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { activateOnSpace, RadioGroup } from "./controls";

const themes = { carbon: "Carbon", paper: "Paper", phosphor: "Phosphor", blueprint: "Blueprint" } as const;
const skins = { "desk-bot": "Desk Bot", "terminal-cat": "Terminal Cat", "crt-ghost": "CRT Ghost", "minimal-led": "Minimal LED" } as const;
const keys = { theme: "traction.workbench.theme.v1", pip: "traction.workbench.pip.v1" } as const;
const defaults = { theme: "carbon" as keyof typeof themes, pip: "desk-bot" as keyof typeof skins, ready: false };
type Preference = keyof typeof keys;

let current = defaults;
const listeners = new Set<() => void>();

function allowed<K extends Preference>(key: K, value: string | null): typeof defaults[K] {
  const choices = key === "theme" ? themes : skins;
  return value && Object.hasOwn(choices, value) ? value as typeof defaults[K] : defaults[key];
}

function update(next: typeof defaults) {
  current = next;
  document.documentElement.dataset.theme = next.theme;
  listeners.forEach((listener) => listener());
}

function onStorage(event: StorageEvent) {
  if (event.storageArea !== window.localStorage) return;
  if (event.key === keys.theme) update({ ...current, theme: allowed("theme", event.newValue) });
  if (event.key === keys.pip) update({ ...current, pip: allowed("pip", event.newValue) });
  if (event.key === null) update({ ...defaults, ready: true });
}

function read<K extends Preference>(key: K) {
  try {
    return allowed(key, localStorage.getItem(keys[key]));
  } catch {
    return defaults[key];
  }
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

let mounts = 0;
export function useWorkbench() {
  const state = useSyncExternalStore(subscribe, () => current, () => defaults);
  useLayoutEffect(() => {
    if (mounts++ === 0) {
      window.addEventListener("storage", onStorage);
      if (!current.ready) update({ theme: read("theme"), pip: read("pip"), ready: true });
    }
    return () => {
      if (--mounts === 0) window.removeEventListener("storage", onStorage);
    };
  }, []);
  return state;
}

function select<K extends Preference>(key: K, value: typeof defaults[K]) {
  update({ ...current, [key]: value });
  try {
    localStorage.setItem(keys[key], value);
  } catch {
    // Keep this selection for the lifetime of the page.
  }
}

export function WorkbenchSettings({ children, className }: { children: ReactNode; className?: string }) {
  const { theme, pip, ready } = useWorkbench();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLAnchorElement>(null);
  const panel = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (open) panel.current?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]')?.focus({ preventScroll: true });
  }, [open]);

  function close() {
    setOpen(false);
    trigger.current?.focus({ preventScroll: true });
  }

  return (
    <div onKeyDown={(event) => {
      if (open && event.key === "Escape") {
        event.preventDefault();
        close();
      }
    }}>
      <div className={className}>
        {children}
        <a id="workbench-trigger" ref={trigger} href="#workbench-settings" hidden={!ready}
          className="workbench-link" aria-controls="workbench-settings" aria-expanded={open}
          onKeyDown={activateOnSpace} onClick={(event) => {
            event.preventDefault();
            if (open) close();
            else setOpen(true);
          }}>
          <span>Theme <strong>{themes[theme]}</strong></span>
          <span>Pip <strong>{skins[pip]}</strong></span>
        </a>
      </div>
      <div id="workbench-settings" ref={panel} className="workbench-settings workbench-material" hidden={!open}>
        <RadioGroup label="Workbench Theme" choices={themes} value={theme} onChange={(value) => select("theme", value)} />
        <RadioGroup label="Pip skin" choices={skins} value={pip} onChange={(value) => select("pip", value)} />
        <a className="workbench-link" href="#workbench-trigger" onKeyDown={activateOnSpace}
          onClick={(event) => { event.preventDefault(); close(); }}>Back to workbench</a>
      </div>
    </div>
  );
}
