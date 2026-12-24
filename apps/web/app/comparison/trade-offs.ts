const revisions = {
  "rubixnet/bounty": "ce3ed9b22e12252ac75e1a5adf4682221ee5f869",
  "hackclub/hackatime": "ad17b576c7f83b4d2b2c71db5d2f3f3f1ed4496f",
  "hackclub/vscode-hackatime": "8403bf8aa27977722f2712c8930854e5f68df3bc",
  "hackclub/kairos": "29170f76006c38eba549426374b29284f7830710",
  "hackclub/lapse": "678ed8c0fba9a30a953a8eb087f848786a020a62",
  "hackclub/lookout": "b4e3b7de352d3e63ade97200b2a62e9b1c94b329",
  "hackclub/hack-hour": "f6f675b438d5edb032fda2734f3875753d644129",
  "hackclub/arcade-constitution": "fc0c8468c2e3fbd4cb4fe0621fc383dea08f34ee",
} as const;

type Repository = keyof typeof revisions;

function source(repo: Repository, path: string, start: number, end: number) {
  const revision = revisions[repo];
  return {
    label: `${repo}@${revision} ${path}:${start}-${end}`,
    href: `https://github.com/${repo}/blob/${revision}/${path.split("/").map(encodeURIComponent).join("/")}#L${start}-L${end}`,
  };
}

type TradeOff = {
  title: string;
  scope: string;
  observations: { text: string; sources: ReturnType<typeof source>[] }[];
};

export const tradeOffs: TradeOff[] = [
  {
    title: "Traction · Local recording and paired sync",
    scope: "0.1.0 · Protocol schema v1 · Baseline inspected December 21, 2026",
    observations: [
      {
        text: "Known folders can be tracked by hand or through a Harness before Pairing, including non-Git Projects. Paired sync sends summaries, absolute and home-relative Project paths, and the OS username. Authorized private history includes these fields. Public profiles use a restricted projection of eligible shared Projects.",
        sources: [
          source("rubixnet/bounty", "docs/adr/0001-track-every-project-folder-with-full-paths.md", 1, 9),
          source("rubixnet/bounty", "docs/protocol.md", 419, 436),
          source("rubixnet/bounty", "docs/protocol.md", 472, 473),
        ],
      },
      {
        text: "Review & Redact lets builders remove optional Frame pixels before submitting an Audit Bundle. Submitted images can carry visible screen contents, and redaction and expiry leave gaps in visual context.",
        sources: [source("rubixnet/bounty", "docs/protocol.md", 615, 631)],
      },
      {
        text: "Presence and Harness signals give reviewers clock context. Reduced telemetry limits that detail. Buffered uploads count toward Logged Hours without proving when work happened.",
        sources: [source("rubixnet/bounty", "docs/protocol.md", 469, 469), source("rubixnet/bounty", "docs/protocol.md", 475, 481)],
      },
    ],
  },
  {
    title: "Hackatime · Editor coverage and bounded estimates",
    scope: "Server source · December 14, 2026 / VS Code v30.2.2007 · November 19, 2026",
    observations: [
      {
        text: "The VS Code extension observes editor and selected terminal, task and debug events. Transcript sync defaults off and the extension passes the opt-out flag when the installed CLI supports it.",
        sources: [
          source("hackclub/vscode-hackatime", "src/wakatime.ts", 839, 870),
          source("hackclub/vscode-hackatime", "package.json", 185, 189),
          source("hackclub/vscode-hackatime", "src/wakatime.ts", 1475, 1515),
        ],
      },
      {
        text: "Compatible clients can hide names or omit paths before sending heartbeats. That can leave program reviewers with less evidence. Shared Project statistics show files, branches and time, and the server assigns bounded heartbeat gaps to AI and other categories. Human involvement still calls for judgment.",
        sources: [
          source("hackclub/hackatime", "docs/configuration/privacy.md", 20, 55),
          source("hackclub/hackatime", "app/javascript/pages/Projects/PublicShow.svelte", 39, 46),
          source("hackclub/hackatime", "app/models/concerns/heartbeatable.rb", 99, 118),
        ],
      },
    ],
  },
  {
    title: "Kairos · Separate clocks with an editor relay",
    scope: "Desktop v0.1.52 · December 15, 2026",
    observations: [
      {
        text: "The reviewed release supports per-user installation with startup on login, editor integration and AI log observation. Its read API reports focus and agent seconds separately. The release documents in-Project paths and network metadata, with optional token and model statistics.",
        sources: [
          source("hackclub/kairos", "README.md", 24, 37),
          source("hackclub/kairos", "README.md", 49, 63),
          source("hackclub/kairos", "crates/server/src/api/read.rs", 708, 723),
        ],
      },
      {
        text: "Builders can pause recording or exclude a folder in Kairos. Relayed editor heartbeats can still reach the original configured destination. Check that tracker’s settings separately.",
        sources: [
          source("hackclub/kairos", "README.md", 57, 63),
          source("hackclub/kairos", "crates/agent/src/api.rs", 584, 617),
        ],
      },
    ],
  },
  {
    title: "Lapse · Publication and audience choices",
    scope: "Application source · December 12, 2026 · Hosted site linked separately",
    observations: [
      {
        text: "A user-started recording can show visible work beyond an editor. Publishing stores Lookout media references and capture times, with Hackatime sync when configured. The legacy storage documentation describes a separate encrypted bucket and leaves the published-media encryption scope unestablished. Traction’s optional Frames are sparser and enter review through submission.",
        sources: [
          source("hackclub/lapse", "apps/server/src/lookoutPublish.ts", 163, 181),
          source("hackclub/lapse", "apps/server/src/lookoutPublish.ts", 201, 218),
          source("hackclub/lapse", "docs/privacy.md", 36, 48),
          source("rubixnet/bounty", "docs/protocol.md", 615, 631),
        ],
      },
      {
        text: "The picker offers Public or Unlisted and tells builders that staff and anyone with an Unlisted link can view it. Public discovery filters to finished public recordings for ordinary viewers.",
        sources: [
          source("hackclub/lapse", "apps/client/src/components/layout/VisibilityPicker.tsx", 50, 66),
          source("hackclub/lapse", "apps/server/src/routers/timelapse.ts", 491, 509),
        ],
      },
    ],
  },
  {
    title: "Lookout · Program-issued capture sessions",
    scope: "Service source · December 12, 2026 · Desktop release listed separately",
    observations: [
      {
        text: "A program supplies a session. Clients upload clips or screenshots, and the service uses the received captures and their timing to validate time and compile a timelapse. Programs can opt out of clips when creating a session.",
        sources: [
          source("hackclub/lookout", "README.md", 27, 39),
          source("hackclub/lookout", "docs/integration.md", 96, 113),
        ],
      },
      {
        text: "The integrating program associates sessions with people or Projects and handles user deletion requests for those sessions.",
        sources: [
          source("hackclub/lookout", "README.md", 35, 39),
          source("hackclub/lookout", "docs/integration.md", 198, 217),
        ],
      },
    ],
  },
  {
    title: "Hack Hour · Historical timer and separate program evidence",
    scope: "Timer source · October 7, 2025 / Arcade program policy · August 14, 2024 snapshot",
    observations: [
      {
        text: "The Slack timer stored session state, a task description and elapsed minutes. Builders could pause or resume the clock.",
        sources: [
          source("hackclub/hack-hour", "src/extensions/slack/index.ts", 134, 164),
          source("hackclub/hack-hour", "src/lib/corelib.ts", 38, 56),
          source("hackclub/hack-hour", "src/clock.ts", 63, 85),
        ],
      },
      {
        text: "Arcade policy required public Git updates and examples of progress for single-session posts, such as screenshots or commits. Builders supplied those artifacts separately from the timer.",
        sources: [source("hackclub/arcade-constitution", "README.md", 55, 65)],
      },
    ],
  },
];
