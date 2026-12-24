"""Verify the tagged GitHub downloads advertised on the install page before deployment."""

from html.parser import HTMLParser
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from release_source import source_name, verify_source
from release_signing import SigningError, verify_manifest

from release import (
    INSTALLERS, RELEASE_DOWNLOADS, ROOT, TARGETS, archive_names, homebrew_cask,
    release_channel, release_identity, release_provenance, verify_checksum,
)


class InstallerCommands(HTMLParser):
    """Read rendered commands, ignoring Next's serialized copies in script tags."""

    def __init__(self):
        super().__init__()
        self.commands = []
        self.choice = None
        self.command = None
        self.source = []

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        if tag == "a" and fields.get("id") == "corresponding-source":
            self.source.append(fields.get("href"))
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


def installer_urls(html, base, tag, source):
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
    if parser.source != [f"{base}/{tag}/{source}"]:
        raise ValueError("missing or mismatched Corresponding Source link")
    return urls


def verify_landing(identity, html, scripts=ROOT / "scripts", base=RELEASE_DOWNLOADS, local_release=None):
    version = identity["version"]
    tag = f"v{version}"
    source = source_name(identity["git_commit"])
    published = local_release is None and base == RELEASE_DOWNLOADS
    if published and identity["worktree_dirty"]:
        raise ValueError("published download verification requires a clean checkout")
    urls = installer_urls(html, base, tag, source)
    with tempfile.TemporaryDirectory() as work:
        def download(name):
            if local_release is not None:
                return local_release / name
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

        sums_file = download("SHA256SUMS")
        if published:
            download("traction-release-key.gpg")
            download("SHA256SUMS.asc")
            verify_manifest(Path(work), os.environ.get("TRACTION_RELEASE_GPG_FINGERPRINT", ""))
        sums = {}
        for line in sums_file.read_text(encoding="ascii").splitlines():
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
            identity["tag"] if local_release is not None else tag, version, identity["git_commit"]
        ):
            raise ValueError(f"published release does not match {tag} at this revision")

        if published:
            channel = release_channel(version, tag)
            if metadata.get("signing_policy") != channel:
                raise ValueError("published release signing policy does not match the tag")
            for record in metadata["targets"]:
                release_provenance(record, metadata, record["target"], channel)

        for name in INSTALLERS:
            if verified(name).read_bytes() != (scripts / name).read_bytes():
                raise ValueError(f"published {tag}/{name} differs from source")

        targets = {record["target"]: record["sha256"] for record in metadata["targets"]}
        for target in TARGETS:
            for archive in archive_names(version, target):
                verified(archive)
                if targets.get(target, {}).get(archive) != sums[archive]:
                    raise ValueError(f"release.json does not match {archive}")

        for name in ("LICENSE", "NOTICE"):
            if verified(name).read_bytes() != (ROOT / name).read_bytes():
                raise ValueError(f"release {name} differs from source")
        archive = verified(source)
        if metadata.get("corresponding_source") != {"archive": source, "sha256": sums[source]}:
            raise ValueError("release.json does not match the Corresponding Source archive")
        verify_source(archive, identity["git_commit"])

        if verified("traction.rb").read_bytes() != homebrew_cask(version, sums).encode("ascii"):
            raise ValueError(f"Homebrew cask does not match the macOS archives for {tag}")


def verify_web_source_links():
    pins = json.loads((ROOT / "docs/notices/web-sources.json").read_text())
    packages = json.loads((ROOT / "package-lock.json").read_text())["packages"]
    urls = set()
    for name, pin in pins.items():
        if packages[f"node_modules/{name}"]["version"] != pin["version"]:
            raise ValueError(f"web source pin does not match the lockfile for {name}")
        url = pin["source"]
        if not re.fullmatch(r"https://github\.com/[\w.-]+/[\w.-]+/archive/[a-f0-9]{40}\.tar\.gz", url):
            raise ValueError(f"invalid upstream source link for {name}")
        urls.add(url)
    for url in sorted(urls):
        subprocess.run([
            "curl", "--disable", "--fail", "--silent", "--show-error", "--head", "--location",
            "--proto", "=https", "--proto-redir", "=https", "--max-time", "30",
            "--retry", "2", "--retry-delay", "1", "--retry-max-time", "90",
            url,
        ], stdout=subprocess.DEVNULL, check=True)


if __name__ == "__main__":
    try:
        identity = release_identity()
        local = Path(sys.argv[1]) if len(sys.argv) == 2 else None
        verify_landing(identity, sys.stdin.buffer.read().decode("utf-8"), local_release=local)
        verify_web_source_links()
    except (OSError, ValueError, KeyError, SigningError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Landing release verification failed: {error}") from error
    print(f"Verified landing downloads for v{identity['version']} at {identity['git_commit']}")
