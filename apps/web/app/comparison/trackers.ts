const traction = "https://github.com/rubixnet/bounty/blob/45ec762/docs";
const hackatime = "https://github.com/hackclub/hackatime/blob/ad17b576c7f83b4d2b2c71db5d2f3f3f1ed4496f";
const kairos = "https://github.com/hackclub/kairos/blob/29170f76006c38eba549426374b29284f7830710";
const lapse = "https://github.com/hackclub/lapse/blob/678ed8c0fba9a30a953a8eb087f848786a020a62";
const lookout = "https://github.com/hackclub/lookout/blob/b4e3b7de352d3e63ade97200b2a62e9b1c94b329";
const wrangler = "https://wrangler.hackclub.com/docs/submit#getting-time-tracking-links";

export const trackers = [
  {
    name: "Traction",
    version: "0.1.0 · Protocol schema v1",
    privacy:
      "Tracks locally before Pairing. Paired sync sends activity summaries, Project names and paths, and the OS username. Raw prompts and file contents are excluded from event records. Visual Proof Mode is off by default. If enabled, Frames stay in the local Vault until explicitly submitted, with redaction available before submission.",
    passive:
      "The daemon tracks known Project folders, including manual work, and picks up Claude Code, OpenCode and Codex activity after setup. It buffers work offline.",
    evidence:
      "Separates Human Active Time, Agent Compute Time and Unverified Autonomous Time using Presence and Harness signals. Reviewers get anchored Audit Bundles, a Flamegraph, Anomaly Pins and any submitted Frames. A reduced Telemetry Tier can limit attribution. The signals guide human review.",
    sources: [
      { label: "Project metadata", href: `${traction}/adr/0001-track-every-project-folder-with-full-paths.md` },
      { label: "Tracking and sync protocol", href: `${traction}/protocol.md` },
      { label: "Audit evidence and limits", href: `${traction}/redteam-step-5.md` },
    ],
  },
  {
    name: "Hackatime",
    version:
      "Server source ad17b57 · December 14, 2026. VS Code extension 30.2.2007 · November 19, 2026.",
    privacy:
      "Ordinary heartbeats send metadata such as file paths, project, language, and available AI activity fields. They exclude file contents, screenshots and keystroke streams. Plugins can hide paths, which can limit verification for program submissions. The cited VS Code release makes local AI transcript scanning opt-in.",
    passive:
      "Compatible integrations emit heartbeats automatically after setup. Coverage depends on the integration. The VS Code extension watches editor changes and selected terminal, task and debug activity.",
    evidence:
      "Shared Project stats include files, branches and time. The server source estimates time from gaps between heartbeats and reports AI and non-AI categories. Supported clients can also send AI and human line-change metadata. These fields provide activity context for reviewers. Human effort during an AI run remains a separate judgment.",
    sources: [
      { label: "Heartbeat privacy", href: `${hackatime}/docs/configuration/privacy.md` },
      { label: "Editor setup", href: "https://hackatime.hackclub.com/docs/getting-started/quick-start" },
      { label: "VS Code release", href: "https://github.com/hackclub/vscode-hackatime/releases/tag/v30.2.2007" },
      { label: "VS Code transcript setting", href: "https://github.com/hackclub/vscode-hackatime/blob/8403bf8aa27977722f2712c8930854e5f68df3bc/src/wakatime.ts#L562-L591" },
      { label: "AI time calculation", href: `${hackatime}/app/models/concerns/heartbeatable.rb#L99-L118` },
      { label: "Shared Project statistics", href: `${hackatime}/app/javascript/pages/Projects/PublicShow.svelte#L12-L46` },
    ],
  },
  {
    name: "Kairos",
    version: "Desktop v0.1.52 · December 15, 2026. Hosted API documentation checked December 16, 2026.",
    privacy:
      "Syncs work times, counts, project names, in-project file paths and country and ISP information. Model and token statistics are optional. Code, prompt and reply text, window titles and tab addresses stay local. It collects activity without screenshots.",
    passive:
      "Starts on login after installation and Hack Club sign-in. It watches supported AI tool logs, WakaTime-compatible editor heartbeats and terminal activity.",
    evidence:
      "Separates focus time, such as prompting, reading, editing and testing, from agent time. Programs can query focus spans and project totals via the API to assess submissions.",
    sources: [
      { label: "Desktop release", href: "https://github.com/hackclub/kairos/releases/tag/v0.1.52" },
      { label: "Tracking and privacy", href: `${kairos}/README.md#L48-L63` },
      { label: "Program API", href: "https://kairos.hackclub.com/docs" },
      { label: "Program use", href: "https://hideout.hackclub.com/rules" },
    ],
  },
  {
    name: "Lapse",
    version: "Hosted build 678ed8c · December 12, 2026.",
    privacy:
      "Lookout receives the screen captures and builds the video. Lapse offers public and unlisted links for published timelapses. Unlisted recordings can be seen by people with the link and by staff. Published videos have no client-side content encryption. Per-device draft encryption applied to the legacy recorder.",
    passive:
      "The user starts a recording in the browser or Lookout desktop app. Capture proceeds during the session, with pause and stop controls. Lapse can sync capture times to Hackatime as heartbeats.",
    evidence:
      "Programs can accept a shared timelapse for review, including for art or hardware work. Reviewers can inspect visible actions and judge the work shown. The recording supplies screen and timing evidence for that judgment.",
    sources: [
      { label: "Hosted build", href: "https://lapse.hackclub.com/" },
      { label: "Recording architecture", href: `${lapse}/AGENTS.md#L17-L27` },
      { label: "Publication visibility", href: `${lapse}/apps/client/src/components/layout/VisibilityPicker.tsx#L50-L66` },
      { label: "Program tracking guide", href: "https://wrangler.hackclub.com/docs/time/" },
      { label: "Submission links", href: wrangler },
    ],
  },
  {
    name: "Lookout",
    version: "Service source b4e3b7d · December 12, 2026. Desktop v0.4.2 · November 10, 2026.",
    privacy:
      "Used directly by Hack Club programs and as the capture backend for Lapse. The recording client uploads screen captures. The integrating program can retrieve the results and decides how to associate a session with a person or Project.",
    passive:
      "Starts from a program-issued session and a user-selected screen source. Capture then runs within that session through the browser or desktop client.",
    evidence:
      "Validates recorded time using the captures it receives and their timing, and compiles a timelapse for the program. A reviewer can use the visible progression to assess the work, including work outside an editor.",
    sources: [
      { label: "Capture design", href: `${lookout}/README.md#L19-L39` },
      { label: "Program integration", href: `${lookout}/docs/integration.md` },
      { label: "Desktop release", href: "https://github.com/hackclub/lookout/releases/tag/v0.4.2" },
      { label: "Hardware program guide", href: "https://coral.hackclub.com/docs/building/hackatime-and-time-tracking-help" },
    ],
  },
  {
    name: "Hack Hour",
    version: "Historical Arcade timer · Source f6f675b · October 7, 2025.",
    privacy:
      "Its API records Slack user and session information with the description the user supplies.",
    passive:
      "Users start and pause the Slack timer manually. The timer counts the running session.",
    evidence:
      "Arcade asked builders to show progress with evidence such as commits or screenshots. Timer entries document time claimed on the task. Reviewers use the submitted progress evidence to judge the work.",
    sources: [
      { label: "Timer and API source", href: "https://github.com/hackclub/hack-hour/blob/f6f675b438d5edb032fda2734f3875753d644129/README.md" },
      { label: "Arcade review rules", href: "https://github.com/hackclub/arcade-constitution" },
    ],
  },
];
