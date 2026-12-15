export const tag = process.env.TRACTION_RELEASE_TAG!;

export function detectOS(agent: string) {
  if (/android|iphone|ipad|ipod|mobile|\bCrOS\b/i.test(agent)) return;
  if (/windows/i.test(agent)) return "windows";
  if (/macintosh|mac os x/i.test(agent)) return "macos";
  if (/linux/i.test(agent)) return "linux";
}

export function installers() {
  // A copied command must outlive the standalone web bundle that advertised it.
  const base = "https://github.com/rubixnet/bounty/releases/download";
  // The assignment returns curl's status. Never execute a partial download.
  const shell = (name: string) =>
    `(installer=$(curl -qfsSL --proto-redir '=https' ${base}/${tag}/install-${name}.sh) && sh -c "$installer" sh ${tag})`;

  return [
    {
      id: "macos",
      label: "macOS",
      icon: "mac",
      hint: "Terminal · Apple Silicon or Intel",
      command: shell("macos"),
    },
    {
      id: "windows",
      label: "Windows",
      icon: "windows",
      hint: "PowerShell · Windows x64",
      command: `$setup = Invoke-WebRequest -UseBasicParsing "${base}/${tag}/install-windows.ps1" -ErrorAction Stop; & ([scriptblock]::Create([Text.Encoding]::UTF8.GetString($setup.RawContentStream.ToArray()))) ${tag}`,
    },
    {
      id: "linux",
      label: "Linux",
      icon: "shell",
      hint: "Shell · Linux x64",
      command: shell("linux"),
    },
    {
      id: "homebrew",
      label: "Homebrew",
      icon: "mac",
      hint: "Terminal · macOS with Homebrew installed",
      command: shell("homebrew"),
    },
  ] as const;
}
