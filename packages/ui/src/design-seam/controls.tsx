"use client";

import { useEffect, type HTMLAttributes, type ReactNode } from "react";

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
