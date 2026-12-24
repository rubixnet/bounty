"""Build test-only releases and exercise an upgrade through the packaged installers."""

import argparse
from contextlib import closing
import http.client
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import stat
import subprocess
import tempfile
import time
import tomllib

from hashlib import file_digest


PRIOR = "0.0.0"
INSTALLERS = ("install-linux.sh", "install-macos.sh", "install-homebrew.sh", "install-windows.ps1")


def sha256(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def check_doctor(cli, env=None):
    result = subprocess.run([cli, "doctor", "--json"], env=env, capture_output=True, text=True, timeout=25)
    # Doctor also diagnoses optional Harness and desktop setup in the fixture.
    assert result.returncode in (0, 1), result.stderr
    report = json.loads(result.stdout)
    assert any(check["code"] == "bus_authenticated" and check["status"] == "ok"
               for check in report["checks"]), report


def check_purge(cli, data, env=None):
    # This runs only in the installer's disposable profile, after the retained
    # data and upgrade assertions. Preserve a user file with an unowned name.
    original_key = (data / "signing.key").read_bytes()
    neighbor = data / "release-user-sentinel"
    neighbor.write_bytes(b"unowned release fixture")
    command = [cli, "uninstall", "--purge-local"]
    subprocess.run([*command, "--dry-run"], env=env, capture_output=True, check=True, timeout=30)
    assert (data / "signing.key").read_bytes() == original_key
    purge = subprocess.run(command, env=env, input="PURGE\n", capture_output=True, text=True, timeout=60)
    assert purge.returncode == 0 and "Local purge complete." in purge.stdout, purge.stderr
    assert not (data / "traction.db").exists() and not (data / "signing.key").exists()
    assert neighbor.read_bytes() == b"unowned release fixture"
    return original_key


def installer_evidence(release, name, record, fixtures):
    expected = record["sha256"][name]
    assert sha256(release / name) == expected, f"assembled archive hash differs for {name}"
    evidence = {
        "archive": name,
        "archive_sha256": expected,
        "platform_signing": record["platform_signing"],
        "daemon_build_provenance": record["daemon_build_provenance"],
    }
    if fixtures.is_dir():
        evidence["prior_version_fixture"] = {
            "version": PRIOR,
            "source_commit": record["git_commit"],
            "description": "Rebuilt Traction daemon with an explicitly lower version using the locked source revision",
        }
    return evidence


def build_fixtures(target, release, output):
    from release import ROOT, TARGETS, archive_names, homebrew_cask, verify_and_unpack, write_archive
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    target_dir = Path.home() / ".cache/traction-cargo-target"
    env = os.environ | {
        "CARGO_TARGET_DIR": str(target_dir), "CARGO_INCREMENTAL": "0", "CARGO_PROFILE_DEV_DEBUG": "0",
    }
    cargo = ["cargo", "build", "-p", "traction-daemon"]
    exe = ".exe" if TARGETS[target][0] == "Windows" else ""
    artifacts = target_dir / "debug"
    fixture = artifacts / "examples" / f"release_upgrade_fixture{exe}"
    subprocess.run([*cargo, "--locked", "--example", "release_upgrade_fixture"], env=env, cwd=ROOT, check=True)

    output.mkdir(parents=True)
    shutil.copy2(fixture, output / f"upgrade-fixture{exe}")
    with tempfile.TemporaryDirectory(prefix="traction-prior-release-") as tmp:
        scratch = Path(tmp)
        for name in ("Cargo.lock", "rust-toolchain.toml"):
            shutil.copyfile(ROOT / name, scratch / name)
        for name in ("crates", "packages"):
            shutil.copytree(ROOT / name, scratch / name, ignore=shutil.ignore_patterns("target", "node_modules"))
        root_manifest = (ROOT / "Cargo.toml").read_text()
        (scratch / "Cargo.toml").write_text(root_manifest.replace(f'version = "{version}"', f'version = "{PRIOR}"', 1))
        daemon_manifest = scratch / "crates/traction-daemon/Cargo.toml"
        daemon_manifest.write_text(
            daemon_manifest.read_text().replace("[package]\n", "[package]\nautobins = false\n", 1)
            + '\n[[bin]]\nname = "traction-prior-fixture"\npath = "src/main.rs"\n'
        )
        subprocess.run([*cargo, "--offline", "--bin", "traction-prior-fixture"], env=env, cwd=scratch, check=True)

        current = release / archive_names(version, target)[0]
        package = scratch / "unpacked"
        package.mkdir()
        verify_and_unpack(current, sha256(current), package)
        packaged = {f"{name}{exe}": package / f"{name}{exe}" for name in ("traction", "traction-daemon", "traction-tray")}
        previous = artifacts / f"traction-prior-fixture{exe}"
        for label, archive_version, programs in (
            ("prior", PRIOR, packaged | {f"traction{exe}": previous, f"traction-daemon{exe}": previous}),
            ("failed", version, packaged | {f"traction-daemon{exe}": fixture}),
        ):
            assets = output / label
            assets.mkdir()
            archive = assets / archive_names(archive_version, target)[0]
            write_archive(archive, programs)
            checksums = {archive.name: sha256(archive)}
            if TARGETS[target][0] == "Darwin":
                # The test mirror serves one native target. Only its pin is exercised on this runner.
                for other in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
                    checksums.setdefault(archive_names(archive_version, other)[0], "0" * 64)
                cask = assets / "traction.rb"
                cask.write_text(homebrew_cask(archive_version, checksums), encoding="ascii")
                checksums[cask.name] = sha256(cask)
            (assets / "SHA256SUMS").write_text(
                "".join(f"{digest}  {name}\n" for name, digest in sorted(checksums.items())), encoding="ascii",
            )
            for installer in INSTALLERS:
                shutil.copy2(ROOT / "scripts" / installer, assets / installer)


def wait_for(predicate, timeout=35):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := predicate():
            return result
        time.sleep(0.05)
    raise AssertionError("timed out waiting for a packaged upgrade checkpoint")


def run_installer(command, env, tag, *, fail=False, interrupt=False, journal=None):
    with tempfile.TemporaryFile() as log:
        with subprocess.Popen(command(tag), env=env(tag), stdout=log, stderr=subprocess.STDOUT) as process:
            try:
                if interrupt:
                    wait_for(lambda: (journal / "fixture-migrated").is_file() or process.poll() is not None)
                    assert (journal / "fixture-migrated").is_file(), read_log(log)
                    coordinator = int((journal / "trial").read_text())
                    os.kill(coordinator, signal.SIGTERM if os.name == "nt" else signal.SIGKILL)
                code = process.wait(timeout=150)
            finally:
                if process.poll() is None:
                    process.kill()
            output = read_log(log)
    if interrupt:
        assert code != 0 and (journal / "fixture-migrated").is_file(), output
    elif fail:
        assert code != 0 and "did not answer its authenticated health check" in output and "previous release was restored" in output, output
        # The failed daemon must have started and actually altered its state.
        assert not journal.exists(), output
    else:
        assert code == 0 and "Authenticated daemon health: ready" in output, output
    return output


def read_log(log):
    log.seek(0)
    return log.read().decode(errors="replace")


def bus_stop(data, pid):
    request = data / f"release-stop-{pid}"
    receipt = data / f"release-stopped-{pid}"
    permit = os.urandom(16).hex()
    request.write_text(permit)
    with closing(http.client.HTTPConnection("127.0.0.1", 41937, timeout=3)) as connection:
        token = (data / "daemon.token").read_text().strip()
        authorization = {"Authorization": f"Bearer {token}"}
        for body, headers, expected in (
            (permit, {}, 401),
            (permit, authorization | {"Origin": "https://example.com"}, 403),
            ("0" * 32, authorization, 404),
            (permit, authorization, 202),
        ):
            connection.request("POST", "/v1/internal/release-stop", body, headers)
            response = connection.getresponse()
            assert response.status == expected
            response.read()
    wait_for(lambda: receipt.exists() and receipt.read_text() == permit)
    request.unlink()
    receipt.unlink()


def exercise_upgrade(fixtures, root, tag, command, env, data, cli, daemon_pids, config_files, receipt):
    exe = ".exe" if os.name == "nt" else ""
    helper = fixtures / f"upgrade-fixture{exe}"
    if os.name != "nt":
        helper.chmod(helper.stat().st_mode | stat.S_IXUSR)
    prior_tag = f"v{PRIOR}"
    shutil.copytree(fixtures / "prior", root / prior_tag)
    good = root / tag
    original = root / ".verified-current"

    def expose(source):
        if good.exists():
            shutil.rmtree(good)
        shutil.copytree(source, good)

    journal = data / "release-upgrade"
    try:
        run_installer(command, env, prior_tag)
        good.rename(original)
        pid, = daemon_pids()
        [(project,)] = read_data(data, "SELECT root_path FROM project LIMIT 1")
        with closing(http.client.HTTPConnection("127.0.0.1", 41937, timeout=3)) as connection:
            token = (data / "daemon.token").read_text().strip()
            connection.request("POST", "/v1/hooks/claude-code", json.dumps({
                "hook_event_name": "SessionStart", "session_id": "upgrade-flush", "cwd": project,
            }), {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
            assert connection.getresponse().status == 200
        bus_stop(data, pid)
        wait_for(lambda: pid not in daemon_pids())
        assert read_data(data, "SELECT session_id FROM project_event WHERE session_id = 'upgrade-flush'")
        subprocess.run([helper, "seed", data], check=True, timeout=25)

        run_installer(command, env, prior_tag)
        subprocess.run([cli, "pause"], env=env(prior_tag), check=True, timeout=10)
        receipt.unlink()
        # An edit inside a Traction-owned file must also survive.
        edited = config_files[0]
        old = edited.read_bytes()
        new = old.replace(b'"timeout": 1', b'"timeout": 2')
        assert old != new
        edited.write_bytes(new)
        persistent = [*config_files, data / "signing.key", data / "signing.pub", data / "daemon.token",
                      data / "device.secret", data / "server.url", data / "server.token", data / "server.key_id",
                      data / "exports/upgrade.traction-bundle", *(data / "vault").iterdir()]
        codex_config = data / "codex-homes.json"
        if codex_config.is_file():
            persistent.append(codex_config)
        original_state = {path: sha256(path) for path in persistent}
        offsets = read_data(data, 'SELECT harness_id, path, "offset" FROM transcript_offset ORDER BY 1,2')
        events = read_data(data, "SELECT event_id FROM project_event ORDER BY event_id")
        assert offsets and events
        version = read_data(data, "PRAGMA user_version")
        assert int(version[0][0]) < 900

        def check_state(expected):
            assert subprocess.check_output([cli, "--version"], env=env(expected), text=True).strip() == f"traction {expected[1:]}"
            assert subprocess.check_output([cli, "pause-status"], env=env(expected), text=True).strip() == "Paused until Resume"
            assert read_data(data, "PRAGMA integrity_check") == [("ok",)]
            assert read_data(data, "PRAGMA user_version") == version
            assert read_data(data, 'SELECT harness_id, path, "offset" FROM transcript_offset ORDER BY 1,2') == offsets
            assert set(events) <= set(read_data(data, "SELECT event_id FROM project_event"))
            assert {path: sha256(path) for path in persistent} == original_state
            subprocess.run([helper, "verify", data], check=True, timeout=10)
            subprocess.run(
                [cli, "verify", data / "exports/upgrade.traction-bundle", "--trusted-key",
                 (data / "signing.pub").read_text().strip()],
                env=env(expected), check=True, timeout=10, stdout=subprocess.DEVNULL,
            )
            assert len(daemon_pids()) == 1
            assert not journal.exists()

        expose(original)
        archive = next(path for path in good.iterdir() if path.name.endswith((".zip", ".tar.gz")))
        with archive.open("ab") as changed:
            changed.write(b"checksum canary")
        pids = daemon_pids()
        bad = subprocess.run(command(tag), env=env(tag), stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, errors="replace", timeout=60)
        assert bad.returncode != 0 and "checksum did not match" in bad.stdout.lower(), bad.stdout
        assert daemon_pids() == pids
        check_state(prior_tag)

        expose(fixtures / "failed")
        run_installer(command, env, tag, fail=True, journal=journal)
        check_state(prior_tag)
        run_installer(command, env, tag, interrupt=True, journal=journal)
        assert read_data(data, "PRAGMA user_version") == [(900,)]
        expose(original)
        result = run_installer(command, env, tag)
        assert "Restored Traction's previous release" in result, result
        check_state(tag)
        assert receipt.exists()
        print("Verified failed and interrupted upgrade recovery, retry, SQLite, Vault, exports, identity, Pairing, pause and tail offsets", flush=True)
    finally:
        if original.exists():
            if good.exists():
                shutil.rmtree(good)
            original.rename(good)


def read_data(data, sql):
    with closing(sqlite3.connect((data / "traction.db").as_uri() + "?mode=ro", uri=True)) as db:
        return db.execute(sql).fetchall()


if __name__ == "__main__":
    from release import TARGETS

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("release", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build_fixtures(args.target, args.release, args.output)
