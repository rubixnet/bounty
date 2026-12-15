"""Verify the tagged GitHub downloads advertised on the install page before deployment."""

from html.parser import HTMLParser
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from release import (
    INSTALLERS, RELEASE_DOWNLOADS, ROOT, TARGETS, archive_names, homebrew_cask,
    release_identity, verify_checksum,
)


class InstallerCommands(HTMLParser):
    """Read rendered commands, ignoring Next's serialized copies in script tags."""

    def __init__(self):
        super().__init__()
        self.commands = []
        self.choice = None
        self.command = None

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        if tag == "input" and fields.get("name") == "installer":
            self.choice = fields.get("value")
        elif tag == "code" and self.choice:
            self.command = ""

    def handle_data(self, data):
        if self.command is not None:
            self.command += data

    def handle_endtag(self, tag):
        if tag == "code" and self.command is not None:
            self.commands.append((self.choice, self.command))
            self.command = None
        elif tag == "fieldset":
            self.choice = None


def installer_urls(html, base, tag):
    parser = InstallerCommands()
    parser.feed(html)
    parser.close()
    expected = {Path(name).stem.removeprefix("install-"): name for name in INSTALLERS}
    urls = {}
    for choice, command in parser.commands:
        name = expected.pop(choice, None)
        # PowerShell quotes the URL. In the shell command the closing
        # parenthesis belongs to the command substitution.
        pattern = r'"(https?://[^"]+)"' if choice == "windows" else r'\s(https?://[^\s)]+)\)'
        links = re.findall(pattern, command)
        if not name or links != [f"{base}/{tag}/{name}"]:
            raise ValueError(f"unexpected installer URL for {choice} on {tag}")
        urls[name] = links[0]
    if expected:
        raise ValueError(f"missing installer URLs for {', '.join(expected)}")
    return urls


def verify_landing(identity, html, scripts=ROOT / "scripts", base=RELEASE_DOWNLOADS):
    version = identity["version"]
    tag = f"v{version}"
    urls = installer_urls(html, base, tag)
    with tempfile.TemporaryDirectory() as work:
        def download(name):
            # The release tests serve the assembled files on an ephemeral loopback port.
            protocols = "=http" if base.startswith("http://127.0.0.1:") else "=https"
            path = Path(work) / name
            result = subprocess.run([
                "curl", "--disable", "--fail", "--silent", "--show-error", "--location",
                "--proto", protocols, "--proto-redir", "=https", "--max-time", "120",
                "--output", str(path), urls[name] if name in INSTALLERS else f"{base}/{tag}/{name}",
            ], stderr=subprocess.PIPE, text=True)
            if result.returncode:
                raise ValueError(f"cannot download {tag}/{name}: {result.stderr.strip()}")
            return path

        sums = {}
        for line in download("SHA256SUMS").read_text(encoding="ascii").splitlines():
            match = re.fullmatch(r"([0-9a-f]{64})  ([\w.+-]+)", line)
            if not match or match[2] in sums:
                raise ValueError("invalid or duplicate SHA256SUMS entry")
            sums[match[2]] = match[1]

        def verified(name):
            if name not in sums:
                raise ValueError(f"missing SHA256SUMS entry for {name}")
            path = download(name)
            verify_checksum(path, sums[name])
            return path

        metadata = json.loads(verified("release.json").read_bytes())
        if (metadata["tag"], metadata["version"], metadata["git_commit"]) != (
            tag, version, identity["git_commit"]
        ):
            raise ValueError(f"published release does not match {tag} at this revision")

        for name in INSTALLERS:
            if verified(name).read_bytes() != (scripts / name).read_bytes():
                raise ValueError(f"published {tag}/{name} differs from source")

        targets = {record["target"]: record["sha256"] for record in metadata["targets"]}
        for target in TARGETS:
            archive, _ = archive_names(version, target)
            verified(archive)
            if targets.get(target, {}).get(archive) != sums[archive]:
                raise ValueError(f"release.json does not match {archive}")

        if verified("traction.rb").read_bytes() != homebrew_cask(version, sums).encode("ascii"):
            raise ValueError(f"Homebrew cask does not match the macOS archives for {tag}")


if __name__ == "__main__":
    try:
        identity = release_identity()
        verify_landing(identity, sys.stdin.buffer.read().decode("utf-8"))
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit(f"Landing release verification failed: {error}") from error
    print(f"Verified published landing downloads for v{identity['version']} at {identity['git_commit']}")
