// Standalone equivalents of the light Hack Club tokens used in theme.css.
// Image viewers provide their own system fonts and need no network assets.
const ink = "#17171d";
const paper = "#ffffff";
const cream = "#fff6eb";
const action = "#be1e3a";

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
      <rect width="560" height="${height}" rx="16" fill="${cream}"/>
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
      <rect width="280" height="28" rx="6" fill="${cream}"/>
      <path d="M6 0h74v28H6a6 6 0 0 1-6-6V6a6 6 0 0 1 6-6Z" fill="${action}"/>
      <text x="40" y="19" text-anchor="middle" font-size="13" font-weight="700" fill="${paper}">Traction</text>
      <text x="180" y="19" text-anchor="middle" font-size="13" font-weight="700">${xml(profile.logged)} logged</text>`);
}
