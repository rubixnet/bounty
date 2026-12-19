"use client";

import { Tabs } from "./controls";

export function ProofExplorer({ children }: { children: React.ReactNode }) {
  return (
    <div className="attack-explorer">
      <Tabs id="attack" label="Inspect attack evidence" tabs={[
        {
          label: "Synthetic HID jiggler",
          content: "On X11, the sensor marked every minute of injected input. The server test used seeded Presence Minutes and put the Red finding first.",
        },
        {
          label: "Scripted OpenCode loop",
          content: "A prompt arrived every three minutes. Each 150-second turn outlasted the 90-second presence window, leaving at least a third of Agent Compute Time unverified.",
        },
        {
          label: "Static or blank Frames",
          content: "The forked daemon signed a valid chain with its own key. Comparing decoded pixels still revealed frozen or blank Frames. Varied control Frames produced no static finding.",
        },
      ]}>
        {children}
      </Tabs>
    </div>
  );
}
