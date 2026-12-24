// SVG images cannot inherit the surrounding document's custom properties.
// Image viewers provide their own system fonts and need no network assets.
const ink = "#141311";
const paper = "#F5F2EB";
const action = "#A62D0E";

type Profile = {
  handle: string;
  url: string;
  logged: string;
  projects: { name: string; logged: string }[];
};

function xml(text: string) {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
}

function svg(profile: Profile, width: number, height: number, artwork: string) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="title">
  <title id="title">${xml(profile.handle)} · Logged Human Active Time · ${xml(profile.logged)}</title>
  <a href="${xml(profile.url)}" aria-label="View Traction profile">
    <g font-family="system-ui, sans-serif" fill="${ink}">${artwork}</g>
  </a>
</svg>`;
}

export function profileCard(profile: Profile) {
  const projects = profile.projects.slice(0, 4);
  const projectRows = projects.map(({ name, logged }, index) => {
    const y = 204 + index * 32;
    const label = name.length > 48 ? `${name.slice(0, 47)}…` : name;
    return `
      <text x="24" y="${y}" font-family="monospace" font-size="14"><title>${xml(name)}</title>${xml(label)}</text>
      <text x="536" y="${y}" text-anchor="end" font-size="14">${xml(logged)}</text>`;
  }).join("");
  const footer = 204 + projects.length * 32;
  const height = footer + 24;
  return svg(profile, 560, height, `
      <rect width="560" height="${height}" rx="16" fill="${paper}"/>
      <text x="24" y="36" font-size="18" font-weight="700" fill="${action}">Traction</text>
      <text x="24" y="68" font-family="monospace" font-size="18" font-weight="700">${xml(profile.handle)}</text>
      <text x="24" y="108" font-size="14">Logged Human Active Time</text>
      <text x="24" y="146" font-size="32" font-weight="700">${xml(profile.logged)}</text>
      <text x="24" y="176" font-size="14" font-weight="700">Shared Projects</text>
      ${projectRows}
      <text x="24" y="${footer}" font-size="14" font-weight="700" fill="${action}">${projects.length ? "View public profile" : "No shared Projects yet"}</text>`);
}

export function readmeBadge(profile: Profile) {
  return svg(profile, 280, 28, `
      <rect width="280" height="28" rx="6" fill="${paper}"/>
      <path d="M6 0h74v28H6a6 6 0 0 1-6-6V6a6 6 0 0 1 6-6Z" fill="${action}"/>
      <text x="40" y="19" text-anchor="middle" font-size="13" font-weight="700" fill="${paper}">Traction</text>
      <text x="180" y="19" text-anchor="middle" font-size="13" font-weight="700">${xml(profile.logged)} logged</text>`);
}

// The Studio uses fictional proofs. Public profile and badge renderers above
// keep their own format and receive only their existing public data.
export const sampleCardThemes = {
  carbon: "Carbon",
  paper: "Paper",
  phosphor: "Phosphor",
  blueprint: "Blueprint",
} as const;

export type SampleCardTheme = keyof typeof sampleCardThemes;
export type SampleCardStyle = "overview" | "story" | "craft" | "compact";

const sampleInks = {
  carbon: { panel: "#1E1C19", well: "#0E0D0B", ink: "#F6F1E7", edge: "#968A75", trace: "#59DE98", mark: "#FF794B" },
  paper: { panel: "#FFFDF6", well: "#EDE8DB", ink: "#241F1A", edge: "#89765B", trace: "#17613C", mark: "#AA300E" },
  phosphor: { panel: "#182428", well: "#0C1618", ink: "#EBFFF3", edge: "#699C8F", trace: "#7CF7A3", mark: "#61F5AC" },
  blueprint: { panel: "#123263", well: "#071A3D", ink: "#F1F8FF", edge: "#699BD0", trace: "#73F2BC", mark: "#6AE7FF" },
} satisfies Record<SampleCardTheme, Record<string, string>>;

const sampleMark = "M4 18 12 4h4L8 18H4Zm9 0 4-7h4l-4 7h-4Z";
const sampleBars = [5, 11, 9, 18, 8, 14, 19];
const mono = 'font-family="ui-monospace, monospace"';

export function sampleFrameMarks(index: number) {
  const traces = [
    "M18 42v-8m7 8V28m7 14v-5m7 5V30M52 29h19m-19 8h11",
    "M18 29h25m-25 7h18m15-11v15m4 0h23",
    "M18 36l4 4 8-11m8 2h25m-25 7h18m15-2h10",
    "M18 42v-6m7 6V25m7 17V32m7 10V27m7 15v-8m7 8V29m7 13V24m7 18V30",
    "m18 28 5 5-5 5m13 0h16m8-8h23m-23 8h15",
    "m18 30 4 4 6-8m7 5h38m-55 9 4 4 6-8m7 5h29",
  ];
  return traces[index];
}

export function sampleProof(style: SampleCardStyle, theme: SampleCardTheme, profile: Profile) {
  const { panel, well, ink, edge, trace, mark } = sampleInks[theme];
  const logged = xml(profile.logged);
  const project = xml(profile.projects[0].name);
  const bars = (x: number, y: number, scale: number) => sampleBars.map((value, i) =>
    `<rect x="${x + i * 8 * scale}" y="${y - value * scale}" width="${4 * scale}" height="${value * scale}" fill="${trace}"/>`).join("");
  const shell = (width: number, height: number, title: string, content: string) =>
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="sample-title">
      <title id="sample-title">${xml(title)}</title>
      <path d="M1 1h${width - 14}l12 12v${height - 14}H1z" fill="${panel}" stroke="${edge}"/>
      <g fill="${ink}" font-family="system-ui, sans-serif">${content}</g>
    </svg>`;

  switch (style) {
    case "compact":
      return shell(315, 48, `Traction sample badge · ${profile.logged} logged`, `
        <path d="${sampleMark}" transform="translate(12 12)" fill="${mark}"/>
        <text x="43" y="30" font-size="16" font-weight="700">Traction</text>
        ${bars(131, 34, 1)}
        <text x="297" y="30" text-anchor="end" font-size="16" ${mono}>${logged} logged</text>`);
    case "story":
      return shell(480, 133, "Sample retry trace · 14:08 failure · 14:09 change · 14:10 retry", `
        <path d="M26 77H454" stroke="${edge}"/>
        <path d="M54 63 239 38 425 53" fill="none" stroke="${trace}" stroke-width="3"/>
        <path d="m54 55 8 8-8 8-8-8z" fill="${mark}"/>
        <circle cx="239" cy="38" r="6" fill="${trace}"/>
        <circle cx="425" cy="53" r="6" fill="${trace}"/>
        <g text-anchor="middle" font-size="18" ${mono}>
          <text x="54" y="101">14:08</text><text x="239" y="101">14:09</text><text x="425" y="101">14:10</text>
        </g>
        <g text-anchor="middle" font-size="16">
          <text x="54" y="121">Failure</text><text x="239" y="121">Change</text><text x="425" y="121">Retry</text>
        </g>`);
    case "craft":
      return shell(480, 230, "Sample Craft Breakdown · 30m human · 21m credited · 42m agent", `
        <path d="M25 32v170m0-170h12m-12 36h7m-7 36h12m-12 36h7m-7 35h12m-12 27h7" stroke="${edge}" fill="none"/>
        <path d="M55 65h386M55 112h386M55 159h386M55 190h386" stroke="${edge}"/>
        <g font-size="19">
          <text x="57" y="52">Human Active Time</text>
          <text x="57" y="99">Credited Time</text>
          <text x="57" y="146">Agent Compute Time</text>
        </g>
        <g text-anchor="end" font-size="23" ${mono}>
          <text x="438" y="52">${logged}</text><text x="438" y="99" fill="${trace}">21m</text><text x="438" y="146">42m</text>
        </g>
        <g font-size="16">
          <text x="57" y="180">Verification loops</text><text x="57" y="211">Rework signals</text>
          <text x="438" y="180" text-anchor="end" ${mono}>4 min</text><text x="438" y="211" text-anchor="end" ${mono}>3 min</text>
        </g>`);
    case "overview":
      return shell(480, 176, `Traction sample card · ${profile.projects[0].name} · ${profile.logged} Human Active Time`, `
        <path d="${sampleMark}" transform="translate(16 10)" fill="${mark}"/>
        <text x="50" y="29" font-size="18" font-weight="700">Traction</text>
        <text x="457" y="29" font-size="15" text-anchor="end" ${mono}>PUBLIC SAMPLE</text>
        <rect x="16" y="44" width="448" height="88" rx="7" fill="${well}" stroke="${edge}"/>
        <text x="31" y="71" font-size="17">Human Active Time</text>
        <text x="30" y="113" font-weight="700" font-size="38" ${mono}>${logged}</text>
        ${bars(324, 115, 2)}
        <text x="18" y="158" font-size="16" ${mono}>${project}</text>
        <text x="460" y="158" font-size="15" text-anchor="end">Shared project</text>`);
  }
}
