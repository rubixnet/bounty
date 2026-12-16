"""Build and verify the release's source archive from a named Git revision."""

import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SOURCE_FILES = {
    "LICENSE", "NOTICE", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
    "crates/traction-tray/Cargo.lock", "package.json", "package-lock.json",
    "crates/traction-core/src/lib.rs", "crates/traction-daemon/src/main.rs",
    "crates/traction-server/src/main.rs", "crates/traction-tray/src/main.rs",
    "packages/ui/src/design-seam/theme.css", "apps/web/app/layout.tsx",
    "packages/opencode-plugin/pnpm-lock.yaml", "apps/web/next.config.mjs",
    "apps/web/scripts/package.mjs", "scripts/release.py", "scripts/web-notices.mjs", "scripts/install-linux.sh",
    "scripts/install-macos.sh", "scripts/install-homebrew.sh", "scripts/install-windows.ps1",
    "docs/source-distribution.md", "docs/deploy.md", "docs/notices/hackclub-design.txt",
    "docs/notices/hackclub-icons.txt", "docs/notices/web-sources.json", "docs/notices/rust-licenses.json",
}


def source_name(commit):
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("expected a full source commit")
    return f"traction-source-{commit}.tar.gz"


def build_source(commit, output):
    source_name(commit)
    with tempfile.TemporaryDirectory(prefix="tr-source-") as work:
        work = Path(work)
        repo_tar = work / "source.tar"
        # Git supplies tracked bytes, file modes, and the commit in the tar header.
        with repo_tar.open("wb") as stream:
            subprocess.run(["git", "archive", "--format=tar", commit], cwd=ROOT, stdout=stream, check=True)
        with tarfile.open(repo_tar) as archive:
            archive.extractall(work, filter="data")

        vendor = subprocess.check_output([
            "cargo", "vendor", "--locked", "--versioned-dirs",
            "--sync", "crates/traction-tray/Cargo.toml", "vendor",
        ], cwd=work)
        with tarfile.open(repo_tar) as tracked, tarfile.open(
            output, "w:gz", pax_headers={"comment": commit}
        ) as archive:
            if tracked.pax_headers.get("comment") != commit:
                raise ValueError("Git archive does not match the requested commit")
            for member in tracked:
                archive.addfile(member, tracked.extractfile(member) if member.isfile() else None)
            archive.add(work / "vendor", arcname="vendor")
            add_bytes(archive, ".cargo/config.toml", vendor)
            add_bytes(archive, "SOURCE-REVISION", f"{commit}\n".encode("ascii"))
            inventory = vendor_inventory(work)
            add_bytes(archive, "RUST-DEPENDENCIES.json", (json.dumps(inventory, indent=2) + "\n").encode())
    verify_source(output, commit)


def add_bytes(archive, name, content):
    member = tarfile.TarInfo(name)
    member.size = len(content)
    archive.addfile(member, io.BytesIO(content))


def vendor_inventory(work):
    reviewed = json.loads((work / "docs/notices/rust-licenses.json").read_text())
    packages = {}
    for path in sorted((work / "vendor").iterdir()):
        spec = tomllib.loads((path / "Cargo.toml").read_text(encoding="utf-8"))["package"]
        notices = sorted(file.name for file in path.iterdir() if file.is_file()
                         and file.name.lower().startswith(("license", "copying", "notice", "copyright")))
        if spec.get("license-file") and spec["license-file"] not in notices:
            notice = path / spec["license-file"]
            if not notice.is_file():
                raise ValueError(f"{path.name} is missing its declared license file")
            notices.append(spec["license-file"])
        if spec.get("license") not in reviewed:
            raise ValueError(f"review the license for {path.name}: {spec.get('license')}")
        packages[path.name] = {"name": spec["name"], "version": spec["version"],
                               "license": spec.get("license"), "notices": notices}
    return packages


def verify_source(path, commit):
    source_name(commit)
    contents = {}
    members = set()
    files = set()
    metadata = SOURCE_FILES | {"SOURCE-REVISION", ".cargo/config.toml", "RUST-DEPENDENCIES.json"}
    with tarfile.open(path, "r|gz") as archive:
        for member in archive:
            if member.name in members:
                raise ValueError(f"duplicate source archive member {member.name}")
            members.add(member.name)
            if member.isfile():
                files.add(member.name)
                if member.size and (member.name in metadata or member.name.endswith("/.cargo-checksum.json")):
                    contents[member.name] = archive.extractfile(member).read()
        if archive.pax_headers.get("comment") != commit:
            raise ValueError("source archive Git metadata does not match the release")

    missing = metadata - contents.keys()
    if missing:
        raise ValueError(f"missing source archive files: {', '.join(sorted(missing))}")
    if contents["SOURCE-REVISION"].decode().strip() != commit:
        raise ValueError("source archive revision does not match the release")
    vendor = tomllib.loads(contents[".cargo/config.toml"].decode())
    if vendor["source"]["vendored-sources"]["directory"] != "vendor":
        raise ValueError("source archive has no Cargo vendor configuration")
    inventory = json.loads(contents["RUST-DEPENDENCIES.json"])
    for lock in ("Cargo.lock", "crates/traction-tray/Cargo.lock"):
        for package in tomllib.loads(contents[lock].decode())["package"]:
            if "source" not in package:
                continue
            key = f"{package['name']}-{package['version']}"
            if key not in inventory:
                raise ValueError(f"source archive is missing vendored {key}")
            checksum = json.loads(contents[f"vendor/{key}/.cargo-checksum.json"])
            if checksum["package"] != package.get("checksum"):
                raise ValueError(f"vendored {key} does not match the lockfile")
            for name in ("Cargo.toml", *inventory[key]["notices"], *checksum["files"]):
                if f"vendor/{key}/{name}" not in files:
                    raise ValueError(f"source archive is missing vendored {key}/{name}")
