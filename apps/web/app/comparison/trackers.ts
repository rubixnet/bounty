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
    starts: ["The daemon watches known Project folders after setup, including manual work.", "It picks up Claude Code, OpenCode and Codex activity and buffers work offline."],
    shared: ["Paired sync sends activity summaries, Project names and paths, and the OS username. Raw prompts and file contents stay out of event records.", "Tracks locally before Pairing. Visual Proof Mode is off by default. If enabled, Frames stay in the local Vault until explicit submission, with redaction available first."],
    evidence: ["Presence and Harness signals separate Human Active Time, Agent Compute Time and Unverified Autonomous Time.", "Anchored Audit Bundles contain a Flamegraph, Anomaly Pins and any submitted Frames."],
    limitation: "A reduced Telemetry Tier can limit attribution. The signals guide human review.",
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
    starts: ["Compatible integrations send heartbeats automatically after setup.", "The VS Code extension watches editor changes and selected terminal, task and debug activity. Coverage depends on the integration."],
    shared: ["Ordinary heartbeats send metadata such as file paths, project, language and available AI activity fields. They exclude file contents, screenshots and keystroke streams.", "The cited VS Code release makes local AI transcript scanning opt-in."],
    evidence: ["Shared Project stats include files, branches and time. The server estimates time from heartbeat gaps and reports AI and non-AI categories.", "Supported clients can send AI and human line-change metadata for context."],
    limitation: "Plugins can hide paths, which can limit program verification. Reviewers still need to judge human effort during an AI run.",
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
    starts: ["Starts at login after installation and Hack Club sign-in.", "Watches supported AI tool logs, WakaTime-compatible editor heartbeats and terminal activity."],
    shared: ["Syncs work times, counts, project names, in-project file paths, country and ISP. Model and token statistics are optional.", "The cited desktop version documents screenshot-free tracking and keeps code, prompt and reply text, window titles and tab addresses local."],
    evidence: ["Separates focus time, such as prompting, reading, editing and testing, from agent time.", "Programs can query focus spans and project totals via the API."],
    limitation: "Check the editor tracker’s privacy settings too when forwarding heartbeats.",
    sources: [
      { label: "Desktop release", href: "https://github.com/hackclub/kairos/releases/tag/v0.1.52" },
      { label: "Tracking and privacy", href: `${kairos}/README.md#L48-L63` },
      { label: "Program API", href: "https://kairos.hackclub.com/docs" },
      { label: "Program use", href: "https://hideout.hackclub.com/rules" },
    ],
  },
  {
    name: "Lapse",
    version: "Source 678ed8c · December 12, 2026. Hosted link below.",
    starts: ["The user starts recording in the browser or Lookout desktop app.", "Capture runs during the session, with pause and stop controls."],
    shared: ["Lookout receives captures and builds the video. Lapse offers public and unlisted publication, and can sync capture times to Hackatime as heartbeats.", "The project documents a separate legacy encrypted storage path."],
    evidence: ["Programs can accept a timelapse for art or hardware work.", "Reviewers judge the visible actions and timing in the chosen capture."],
    limitation: "Staff and people with the link can view an unlisted recording. The pinned source identifies the published video flow. Hosted deployment and legacy draft encryption scope are unconfirmed here.",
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
    starts: ["A program issues a session and the user selects a screen source.", "Capture then runs through the browser or desktop client."],
    shared: ["The client uploads captures. Used directly by Hack Club programs and as Lapse’s capture backend.", "The integrating program retrieves results and associates sessions with a person or Project."],
    evidence: ["Lookout validates time from the received captures and their timing.", "A compiled timelapse helps reviewers judge visible progress outside an editor."],
    limitation: "What the reviewer sees depends on the selected source.",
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
    starts: ["Users start and pause a Slack timer manually.", "The timer counts the running session."],
    shared: ["The Slack flow records user and session information and the task description.", "The historical README also documents an API."],
    evidence: ["Timer entries document time claimed on the task.", "Arcade asked builders for separate progress evidence such as commits or screenshots. Reviewers judge the work from that evidence."],
    limitation: "The timer records elapsed minutes. The builder supplies progress evidence.",
    sources: [
      { label: "Timer and API source", href: "https://github.com/hackclub/hack-hour/blob/f6f675b438d5edb032fda2734f3875753d644129/README.md" },
      { label: "Arcade review rules", href: "https://github.com/hackclub/arcade-constitution" },
    ],
  },
];
