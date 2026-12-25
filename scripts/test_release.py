import base64
from contextlib import contextmanager
from functools import partial
from http.server import HTTPServer, SimpleHTTPRequestHandler
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
from threading import Thread
import unittest
from unittest.mock import patch
import zipfile

import release_signing
from verify_landing import verify_landing
from release_evidence import (CI_CHECKS, INSTALLERS as INSTALLER_REPORTS, SYSTEMS, UPGRADE,
                              verify_ci, verify_release, write)
from release_source import SOURCE_FILES, add_bytes, source_name, verify_source
from release import (
    ARTIFACT_PREFIX,
    INSTALLERS,
    RELEASE_DOWNLOADS,
    TARGETS,
    ROOT,
    archive_names,
    assemble,
    build,
    package_release,
    publication_flags,
    release_channel,
    validate_workflow_ref,
    sha256,
    source_offer,
    shipped_executables,
    verify_and_unpack,
    write_archive,
)

SUBMISSION = "84d2136e-6bfc-4d4e-9d94-427612f84bb5"
CANARY = "synthetic-private-value"


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        # The synthetic tagged archives are local fixtures, even when the
        # surrounding test suite runs in a GitHub push workflow.
        self.enterContext(patch.dict(os.environ, {"GITHUB_EVENT_NAME": "workflow_dispatch"}))
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.identity = {
            "version": "0.1.0",
            "tag": "v0.1.0",
            "git_commit": "a" * 40,
            "worktree_dirty": False,
        }

    def source_fixture(self, omit=None):
        commit = self.identity["git_commit"]
        path = self.root / source_name(commit)
        files = {name: b"fixture" for name in SOURCE_FILES}
        files.update({
            "Cargo.lock": b'version = 4\n[[package]]\nname = "fixture"\nversion = "1.0.0"\n'
                          b'source = "registry+https://example.invalid"\nchecksum = "digest"\n',
            "crates/traction-tray/Cargo.lock": b'version = 4\npackage = []\n',
            "SOURCE-REVISION": commit.encode("ascii"),
            ".cargo/config.toml": b'[source.vendored-sources]\ndirectory = "vendor"\n',
            "RUST-DEPENDENCIES.json": b'{"fixture-1.0.0":{"notices":["LICENSE"]}}',
            "vendor/fixture-1.0.0/.cargo-checksum.json": b'{"package":"digest","files":{"src/lib.rs":"hash"}}',
            "vendor/fixture-1.0.0/Cargo.toml": b"manifest",
            "vendor/fixture-1.0.0/LICENSE": b"license",
            "vendor/fixture-1.0.0/src/lib.rs": b"source",
        })
        with tarfile.open(path, "w:gz", pax_headers={"comment": commit}) as archive:
            for name, contents in files.items():
                if name != omit:
                    add_bytes(archive, name, contents)
        return path

    def test_missing_source_item_or_revision_fails(self):
        verify_source(self.source_fixture(), self.identity["git_commit"])
        for name in SOURCE_FILES | {"SOURCE-REVISION", "RUST-DEPENDENCIES.json", ".cargo/config.toml"}:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "missing source archive"):
                verify_source(self.source_fixture(omit=name), self.identity["git_commit"])
        for name in ("LICENSE", "src/lib.rs"):
            path = f"vendor/fixture-1.0.0/{name}"
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, f"vendored fixture-1.0.0/{name}"):
                verify_source(self.source_fixture(omit=path), self.identity["git_commit"])
        with self.assertRaisesRegex(ValueError, "Git metadata"):
            verify_source(self.source_fixture(), "b" * 40)

    def test_changed_archive_is_rejected_before_unpacking(self):
        payload = self.root / "payload"
        payload.write_bytes(b"original")
        for extension in ("tar.gz", "zip"):
            with self.subTest(extension=extension):
                archive = self.root / f"release.{extension}"
                write_archive(archive, {"payload": payload})
                checksum = sha256(archive)
                unpacked = self.root / f"unpacked-{extension}"
                verify_and_unpack(archive, checksum, unpacked)
                self.assertEqual((unpacked / "payload").read_bytes(), b"original")

                with archive.open("ab") as stream:
                    stream.write(b"changed")
                rejected = self.root / f"rejected-{extension}"
                with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                    verify_and_unpack(archive, checksum, rejected)
                self.assertFalse(rejected.exists())

    def target_evidence(self):
        downloads = self.root / "downloads"
        for target, (system, arch) in TARGETS.items():
            folder = downloads / f"{ARTIFACT_PREFIX}{target}"
            folder.mkdir(parents=True)
            checksums = {}
            for name in archive_names(self.identity["version"], target):
                artifact = folder / name
                payload = folder / "SOURCE.txt"
                payload.write_bytes(source_offer(self.identity).encode("ascii"))
                write_archive(artifact, {"LICENSE": ROOT / "LICENSE", "NOTICE": ROOT / "NOTICE", "SOURCE.txt": payload})
                checksums[name] = sha256(artifact)
            (folder / "evidence.json").write_text(json.dumps({
                **self.identity,
                "target": target,
                "os": system,
                "architecture": arch,
                "authenticated_cli_smoke": "passed",
                "daemon_build_provenance": {"state": "self_built"},
                "platform_signing": "not_applicable" if system == "Linux" else "not_performed",
                "sha256": checksums,
            }), encoding="utf-8")
        return downloads

    def test_evidence_gate_requires_each_job_and_installer_report(self):
        commit = self.identity["git_commit"]
        release = self.root / f"traction-release-{commit}"
        assemble(self.identity, self.target_evidence(), release, self.source_fixture())
        manifest = json.loads((release / "release.json").read_text())
        required_release = []
        for channel, (target, removal) in INSTALLER_REPORTS.items():
            path = self.root / f"{channel}-{commit}" / f"{channel.split('-')[0]}-install.json"
            record = next(entry for entry in manifest["targets"] if entry["target"] == target)
            archive = archive_names(self.identity["version"], target)[0]
            write(path, {
                "git_commit": commit, "worktree_dirty": False, "target": target,
                "archive": archive, "tag": self.identity["tag"],
                "archive_sha256": record["sha256"][archive], "archive_bytes": (release / archive).stat().st_size,
                "platform_signing": record["platform_signing"], "daemon_build_provenance": record["daemon_build_provenance"],
                "prior_version_fixture": {"version": "0.0.0", "source_commit": commit},
                "checks": [UPGRADE, "doctor authenticated daemon", "authenticated HTTP health", removal,
                           "confirmed local purge and fresh identity on reinstall"],
                "cold_seconds_to_authenticated_health": 14, "target_seconds": 15, "within_target": True,
            })
            required_release.append(path)
        links = self.root / f"release-links-{commit}" / "proof.json"
        write(links, {"git_commit": commit, "source": manifest["corresponding_source"],
                      "verification": "rendered links and assembled bytes"})
        required_release.extend((links, release / source_name(commit), release / "NOTICE"))
        required_ci = []
        for suite, checks in CI_CHECKS.items():
            for system in ("ubuntu-latest",) if suite == "web" else SYSTEMS:
                folder = self.root / f"ci-{suite}-{system}-{commit}"
                proof = folder / "proof.json"
                write(proof, {"git_commit": commit, "system": system, "checks": checks})
                required_ci.append(proof)
                if suite == "web":
                    path = folder / "web-dependencies.json"
                    write(path, {"revision": commit, "dependencies": {"next": {}, "@hackclub/icons": {}}})
                    required_ci.append(path)
                if suite == "budget":
                    path = folder / "budget-report.json"
                    metrics = {"gated": {"peak": 10}, "recorded": {"peak": 10},
                               "cpu": {"ratio": 0, "wall_ns": 100}, "samples": [{}, {}]}
                    write(path, {"os": SYSTEMS[system], "pass": True, "failures": [],
                                 "config": {"warmup_secs": 30, "window_secs": 60},
                                 **metrics, "extra": metrics})
                    required_ci.append(path)

        for verify, required in ((verify_ci, required_ci), (verify_release, required_release)):
            verify(self.root, commit)
            for path in required:
                with self.subTest(absent=path.name, artifact=path.parent.name):
                    moved = path.rename(path.with_suffix(".missing"))
                    try:
                        with self.assertRaises(FileNotFoundError):
                            verify(self.root, commit)
                    finally:
                        moved.rename(path)

    def test_manifest_covers_the_exact_archives_and_release_identity(self):
        output = self.root / "release"
        assemble(self.identity, self.target_evidence(), output, self.source_fixture())
        manifest = output / "release.json"
        identity = json.loads(manifest.read_text(encoding="utf-8"))
        self.assertEqual(identity["git_commit"], self.identity["git_commit"])
        self.assertEqual(identity["tag"], self.identity["tag"])
        self.assertEqual({entry["target"] for entry in identity["targets"]}, set(TARGETS))
        sums = dict(line.split("  ")[::-1]
                    for line in (output / "SHA256SUMS").read_text().splitlines())
        self.assertEqual(len(sums), 17)
        self.assertIn("install-linux.sh", sums)
        self.assertIn("install-macos.sh", sums)
        self.assertIn("install-homebrew.sh", sums)
        self.assertIn("install-windows.ps1", sums)
        self.assertIn("traction.rb", sums)
        self.assertEqual(
            sums, {path.name: sha256(path) for path in output.iterdir() if path.name != "SHA256SUMS"}
        )
        cask = (output / "traction.rb").read_text()
        self.assertIn('version "0.1.0"', cask)
        for arch, target in (("arm", "aarch64-apple-darwin"), ("intel", "x86_64-apple-darwin")):
            archive = archive_names(self.identity["version"], target)[0]
            self.assertIn(
                f'on_{arch} do\n    sha256 "{sums[archive]}"\n'
                f'    url "{RELEASE_DOWNLOADS}/v0.1.0/{archive}"\n  end',
                cask,
            )

    def test_signed_assembly_rejects_unsigned_native_evidence(self):
        downloads = self.target_evidence()
        with self.assertRaisesRegex(ValueError, "signing policy mismatch"):
            assemble(self.identity, downloads, self.root / "release", self.source_fixture(), signing="signed")
        for path in downloads.glob("*/evidence.json"):
            record = json.loads(path.read_bytes())
            path.write_text(json.dumps(record | {"signing_policy": "stable"}))
        with self.assertRaisesRegex(ValueError, "required signing evidence missing"):
            assemble(self.identity, downloads, self.root / "unsigned-stable",
                     self.source_fixture(), signing="signed")

    def test_only_canonical_tags_matching_cargo_are_accepted(self):
        for version, channel in [("1.2.3", "stable"), ("0.2.0-beta.1", "beta")]:
            self.assertEqual(release_channel(version, f"v{version}"), channel)
        for version, tag in [
            ("0.2.0-beta.1", "v0.2.0"), ("0.2.0-beta.1", "0.2.0-beta.1"),
            ("01.2.3", "v01.2.3"), ("1.2.3+build", "v1.2.3+build"),
            ("1.2.3-beta.0", "v1.2.3-beta.0"), ("1.2.3-beta.01", "v1.2.3-beta.01"),
            ("1.2.3-rc.1", "v1.2.3-rc.1"), ("1.2.3", "v1.2.3\n"),
        ]:
            with self.subTest(version=version, tag=tag), self.assertRaises(ValueError):
                release_channel(version, tag)

    @patch.dict(os.environ, {"GITHUB_EVENT_NAME": "push"})
    def test_tag_push_rejects_unsigned_assembly(self):
        for version in ("0.1.0", "0.2.0-beta.1"):
            identity = self.identity | {"version": version, "tag": f"v{version}"}
            with self.subTest(version=version), self.assertRaisesRegex(ValueError, "tag builds require signing"):
                assemble(identity, self.root / "downloads", self.root / "release", self.source_fixture())

    def test_signed_runs_require_a_protected_official_ancestor_and_dispatch_never_publishes(self):
        identity = self.identity | {"version": "0.2.0-beta.1", "tag": "v0.2.0-beta.1"}
        context = dict(unsigned=False, official=True, protected=True, on_main=True,
                       event="push", ref="refs/tags/v0.2.0-beta.1", sha=identity["git_commit"])
        self.assertEqual(validate_workflow_ref(identity, **context), "beta")
        for changes in ({"official": False}, {"protected": False}, {"on_main": False},
                        {"unsigned": True}, {"sha": "b" * 40}, {"ref": "refs/tags/v0.2.0"}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                validate_workflow_ref(identity, **(context | changes))
        rehearsal = identity | {"tag": None}
        self.assertEqual(validate_workflow_ref(rehearsal, **(context | {
            "event": "workflow_dispatch", "ref": "refs/heads/main",
        })), "beta")
        self.assertEqual(validate_workflow_ref(rehearsal, **(context | {
            "event": "workflow_dispatch", "ref": "refs/heads/candidate", "unsigned": True, "on_main": False,
        })), "unsigned")
        with self.assertRaisesRegex(ValueError, "tagged revision"):
            publication_flags(rehearsal, self.root, "")

    @unittest.skipUnless(shutil.which("gpg") and shutil.which("gpgv"), "OpenPGP executables unavailable")
    def test_beta_manifest_requires_fingerprint_and_signature_and_cannot_become_stable(self):
        self.identity.update(version="0.2.0-beta.1", tag="v0.2.0-beta.1")
        downloads = self.target_evidence()
        statements = []
        for target in TARGETS:
            path = downloads / f"{ARTIFACT_PREFIX}{target}" / "evidence.json"
            record = json.loads(path.read_bytes())
            statement = dict(version=self.identity["version"], git_commit=self.identity["git_commit"],
                             target_triple=target, signature="1" * 128)
            statements.append(statement)
            record.update(signing_policy="beta", daemon_build_provenance={"state": "ci_signed", "statement": statement})
            path.write_text(json.dumps(record))
        output = self.root / "release"
        with patch("release.verify_build_statements") as verify:
            assemble(self.identity, downloads, output, self.source_fixture(), signing="signed")
            verify.assert_called_once_with(statements)

        # This disposable key signs only synthetic test assets.
        keyhome = self.root / "test-key"
        keyhome.mkdir(mode=0o700)
        gpg = ["gpg", "--homedir", str(keyhome), "--batch"]
        try:
            # Avoid relying on an empty command-line argument reaching GPG
            # through the Windows process argument parser.
            subprocess.run([*gpg, "--generate-key"], check=True, timeout=60, input=(
                b"Key-Type: eddsa\nKey-Curve: ed25519\nKey-Usage: sign\n"
                b"Name-Real: Traction Release Fixture\nExpire-Date: 1d\n"
                b"%no-protection\n%commit\n"
            ))
            listing = subprocess.check_output([*gpg, "--with-colons", "--list-secret-keys"], text=True)
            fingerprint = next(line.split(":")[9] for line in listing.splitlines() if line.startswith("fpr:"))
            key = base64.b64encode(subprocess.check_output([*gpg, "--export-secret-keys", fingerprint])).decode()
        finally:
            subprocess.run(["gpgconf", "--homedir", str(keyhome), "--kill", "gpg-agent"], check=True)
        with self.assertRaisesRegex(release_signing.SigningError, "fingerprint"):
            release_signing.sign_manifest(output, "", key)
        with self.assertRaisesRegex(release_signing.SigningError, "read release public key"):
            publication_flags(self.identity, output, fingerprint)
        release_signing.sign_manifest(output, fingerprint, key)
        with patch("release.verify_build_statements") as verify:
            self.assertEqual(publication_flags(self.identity, output, fingerprint), "--prerelease --latest=false")
            verify.assert_called_once_with(statements)
        with self.assertRaisesRegex(release_signing.SigningError, "pinned fingerprint"):
            publication_flags(self.identity, output, "A" * 40)
        with self.assertRaisesRegex(ValueError, "checksum entries"):
            publication_flags(self.identity | {"version": "0.2.0", "tag": "v0.2.0"}, output, fingerprint)
        manifest = output / "SHA256SUMS"
        manifest.write_bytes(manifest.read_bytes().replace(b"  release.json", b"  wrong.json"))
        with self.assertRaisesRegex(release_signing.SigningError, "detached release signature"):
            publication_flags(self.identity, output, fingerprint)

    def test_landing_requires_the_published_distribution(self):
        mirror = self.root / "downloads-public"
        published = mirror / self.identity["tag"]
        assemble(self.identity, self.target_evidence(), published, self.source_fixture())
        scripts = self.root / "scripts"
        scripts.mkdir()
        for name in INSTALLERS:
            shutil.copyfile(published / name, scripts / name)

        class Handler(SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

        server = self.enterContext(HTTPServer(("127.0.0.1", 0), partial(Handler, directory=str(mirror))))
        thread = Thread(target=server.serve_forever)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        base = f"http://127.0.0.1:{server.server_port}"

        page = "<fieldset>" + "".join(
            f'<input name="installer" value="{choice}"><code>{command}</code>'
            for choice, command in [
                ("macos", f'(installer=$(curl -qfsSL {base}/v0.1.0/install-macos.sh) &amp;&amp; sh ...)'),
                ("linux", f'(installer=$(curl -qfsSL {base}/v0.1.0/install-linux.sh) &amp;&amp; sh ...)'),
                ("homebrew", f'(installer=$(curl -qfsSL {base}/v0.1.0/install-homebrew.sh) &amp;&amp; sh ...)'),
                ("windows", f'Invoke-WebRequest -UseBasicParsing &quot;{base}/v0.1.0/install-windows.ps1&quot;'),
            ]
        ) + "</fieldset><code>traction doctor</code>"
        source = source_name(self.identity["git_commit"])
        page += f'<a id="corresponding-source" href="{base}/v0.1.0/{source}">Corresponding source</a>'

        def check(identity=self.identity, html=page):
            verify_landing(identity, html, scripts, base)

        check()
        # The release is intact, and serialized page data still has the right
        # links. Only the commands a visitor can see have changed.
        for bad_page in [
            page.replace("v0.1.0/", "v0.0.1/", 1),
            page.replace("install-windows.ps1", "install-linux.sh"),
            page.replace("install-windows.ps1", "install-windows.ps1)"),
            page.replace("install-linux.sh", "install-linux.sh?stale"),
            page.replace(base, "https://example.invalid", 1),
            page.replace('name="installer"', 'name="other"', 1),
            page + page,
        ]:
            with self.subTest(html=bad_page), self.assertRaisesRegex(ValueError, "installer URL"):
                check(html=bad_page + f"<script>{page}</script>")
        with self.assertRaisesRegex(ValueError, "cannot download v0.0.1/SHA256SUMS"):
            check(self.identity | {"version": "0.0.1"}, page.replace("v0.1.0/", "v0.0.1/"))
        with self.assertRaisesRegex(ValueError, "revision"):
            check(self.identity | {"git_commit": "b" * 40}, page.replace(source, source_name("b" * 40)))
        with self.assertRaisesRegex(ValueError, "Corresponding Source link"):
            check(html=page.replace(source, source_name("b" * 40)))
        script = scripts / "install-linux.sh"
        script.write_bytes(b"stale")
        with self.assertRaisesRegex(ValueError, "install-linux.sh differs from source"):
            check()
        shutil.copyfile(published / script.name, script)

        archives = [name for target in TARGETS for name in archive_names(self.identity["version"], target)]
        for name in ("SHA256SUMS", "release.json", *INSTALLERS, "traction.rb", "LICENSE", "NOTICE", source, *archives):
            with self.subTest(missing=name):
                path = published / name
                saved = path.rename(path.with_name(f"{name}.missing"))
                try:
                    with self.assertRaisesRegex(ValueError, f"cannot download v0.1.0/{name}"):
                        check()
                finally:
                    saved.rename(path)

        for name in ("install-windows.ps1", archives[0]):
            asset = published / name
            original = asset.read_bytes()
            asset.write_bytes(b"corrupt")
            with self.assertRaisesRegex(ValueError, f"SHA-256 mismatch for {name}"):
                check()
            asset.write_bytes(original)

        manifest = published / "SHA256SUMS"
        original = manifest.read_text()
        manifest.write_text(original + original)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            check()
        cask = published / "traction.rb"
        digest = sha256(cask)
        cask.write_text(cask.read_text().replace("v0.1.0/", "v0.0.1/"))
        manifest.write_text(original.replace(digest, sha256(cask)))
        with self.assertRaisesRegex(ValueError, "Homebrew cask"):
            check()

    def test_assembly_refuses_evidence_from_another_revision(self):
        downloads = self.target_evidence()
        with self.assertRaisesRegex(ValueError, "release identity mismatch"):
            assemble(self.identity | {"git_commit": "b" * 40}, downloads, self.root / "release", self.source_fixture())

    def test_assembly_refuses_bytes_that_differ_from_the_smoke_tested_release(self):
        downloads = self.target_evidence()
        target = next(iter(TARGETS))
        archive, _ = archive_names(self.identity["version"], target)
        (downloads / f"{ARTIFACT_PREFIX}{target}" / archive).write_bytes(b"changed in transit")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            assemble(self.identity, downloads, self.root / "release", self.source_fixture())

    def test_assembly_requires_complete_and_platform_specific_signing_evidence(self):
        downloads = self.target_evidence()
        target = next(iter(TARGETS))
        record_path = downloads / f"{ARTIFACT_PREFIX}{target}" / "evidence.json"
        record = json.loads(record_path.read_text(encoding="utf-8"))
        record["platform_signing"] = "developer_id_notarized"
        record["platform_verification"] = {
            "tool": "codesign", "result": "passed", "executables": shipped_executables("Darwin"),
        }
        record["notarization"] = {"status": "Accepted", "submission_id": SUBMISSION}
        for bad_fields in (
            {"platform_signing": "authenticode_verified"},
            {"platform_signing": None},
            {"platform_verification": record["platform_verification"] | {"executables": ["traction"]}},
            {"notarization": record["notarization"] | {"status": "Invalid"}},
            {"notarization": {"status": "Accepted"}},
        ):
            with self.subTest(bad_fields=bad_fields), tempfile.TemporaryDirectory(dir=self.root) as work:
                record_path.write_text(json.dumps(record | bad_fields), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "invalid platform signing evidence"):
                    assemble(self.identity, downloads, Path(work) / "release", self.source_fixture())
        record_path.write_text(json.dumps(record), encoding="utf-8")
        assemble(self.identity, downloads, self.root / "release", self.source_fixture())


class ReleaseSigningTests(unittest.TestCase):
    def package_fixture(self, system, credentials):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.bin_dir = self.root / "cargo"
        self.bin_dir.mkdir()
        self.output = self.root / "output"
        self.output.mkdir()
        for name in shipped_executables(system)[1:]:
            (self.bin_dir / name).write_bytes(name.encode("ascii"))
        target = next(target for target, (os_name, _) in TARGETS.items() if os_name == system)
        self.archive_names = archive_names("0.1.0", target)
        return package_release(system, credentials, self.bin_dir, self.output, *self.archive_names,
                               {"version": "0.1.0", "git_commit": "a" * 40})

    def check_packaged_bytes(self, system, checksums, suffix):
        cli, daemon, tray, server = shipped_executables(system)
        unpacked = self.root / "unpacked"
        for archive, members in zip(self.archive_names, ((cli, daemon, tray), (server,)), strict=True):
            self.assertEqual(checksums[archive], sha256(self.output / archive))
            verify_and_unpack(self.output / archive, checksums[archive], unpacked / archive)
            self.assertEqual({f.name for f in (unpacked / archive).iterdir()}, {*members, "LICENSE", "NOTICE", "SOURCE.txt"})
            for name in members:
                source = self.bin_dir / (daemon if name == cli else name)
                self.assertEqual((unpacked / archive / name).read_bytes(), source.read_bytes() + suffix)

    def test_platforms_with_no_credentials_package_and_verify_both_archives(self):
        for system, state in (("Darwin", "not_performed"), ("Windows", "not_performed"), ("Linux", "not_applicable")):
            with self.subTest(system=system), patch.dict(os.environ, {}, clear=True), patch("release_signing.subprocess.run") as native:
                checksums, evidence = self.package_fixture(system, release_signing.take_credentials(system))
                self.assertEqual(evidence, {"platform_signing": state})
                self.check_packaged_bytes(system, checksums, b"")
                native.assert_not_called()

    def test_credentials_are_independent_and_removed_from_the_child_environment(self):
        for system, names, other in (
            ("Darwin", release_signing.MAC_SECRETS, release_signing.WINDOWS_SECRETS),
            ("Windows", release_signing.WINDOWS_SECRETS, release_signing.MAC_SECRETS),
        ):
            credentials = dict.fromkeys(names, CANARY)
            with self.subTest(system=system), patch.dict(os.environ, credentials | {other[0]: CANARY}, clear=True):
                self.assertEqual(release_signing.take_credentials(system), credentials)
                self.assertFalse(set(os.environ) & set((*names, *other)))

    def test_partial_credentials_stop_before_building(self):
        for target, (system, arch) in TARGETS.items():
            if system == "Linux":
                continue
            names = release_signing.MAC_SECRETS if system == "Darwin" else release_signing.WINDOWS_SECRETS
            with (
                self.subTest(target=target),
                patch.dict(os.environ, {names[0]: CANARY}, clear=True),
                patch("release.platform.system", return_value=system),
                patch("release.platform.machine", return_value=arch),
                patch("release.release_identity", return_value={"version": "1.0.0", "tag": "v1.0.0"}),
            ):
                with self.assertRaisesRegex(release_signing.SigningError, names[1]) as error:
                    build(target, Path("unused"))
                self.assertNotIn(CANARY, str(error.exception))

    def test_official_build_requires_provenance_and_native_signing_credentials(self):
        for target, (system, arch) in TARGETS.items():
            with (
                self.subTest(target=target),
                patch.dict(os.environ, {}, clear=True),
                patch("release.platform.system", return_value=system),
                patch("release.platform.machine", return_value=arch),
                patch("release.release_identity", return_value={"version": "1.0.0", "tag": "v1.0.0"}),
            ):
                with self.assertRaisesRegex(release_signing.SigningError, "TRACTION_CI_SIGNING_SEED"):
                    build(target, Path("unused"), signing="signed")
                if system != "Linux":
                    os.environ["TRACTION_CI_SIGNING_SEED"] = CANARY
                    with self.assertRaisesRegex(release_signing.SigningError, "native signing credentials"):
                        build(target, Path("unused"), signing="signed")

    @contextmanager
    def fake_native_tools(self, system, fail=None, notary=None):
        self.verified = []
        self.keychain_deleted = False
        signtool = Path("signtool.exe")

        def sign(binary):
            self.assertNotEqual(binary.parent, self.bin_dir)
            binary.write_bytes(binary.read_bytes() + b"|signed")

        def verify(binary):
            self.assertTrue(binary.parent.name.startswith("unpacked-"))
            self.assertTrue(binary.read_bytes().endswith(b"|signed"))
            self.verified.append(binary.name)

        def run(args, **kwargs):
            stdout = b""
            command = args[:2]
            stage = None
            if command == ["security", "find-identity"]:
                stdout = f'  1) {"F" * 40} "Developer ID Application: Example (TEAM)"\n'.encode()
            elif command == ["security", "delete-keychain"]:
                self.keychain_deleted = True
            elif command == ["/usr/bin/codesign", "--force"]:
                stage = "sign"
                self.assertIn("--timestamp", args)
                self.assertIn("runtime", args)
                sign(args[-1])
            elif args[:3] == ["xcrun", "notarytool", "submit"]:
                stage = "notarize"
                with zipfile.ZipFile(args[3]) as upload:
                    self.assertCountEqual(upload.namelist(), shipped_executables(system))
                    self.assertTrue(all(upload.read(name).endswith(b"|signed") for name in upload.namelist()))
                stdout = notary if notary is not None else json.dumps({"status": "Accepted", "id": SUBMISSION}).encode()
            elif command == ["/usr/bin/codesign", "--verify"]:
                stage = "verify"
                self.assertIn("--check-notarization", args)
                self.assertIn(f"={release_signing.DEVELOPER_ID} and notarized", args)
                verify(args[-1])
            elif command == [signtool, "sign"]:
                stage = "sign"
                self.assertEqual(kwargs["env"]["AZURE_CLIENT_SECRET"], CANARY)
                self.assertIn("/td", args)
                for binary in args[-3:]:
                    sign(binary)
            elif command == [signtool, "verify"]:
                stage = "verify"
                self.assertEqual(args[2:5], ["/pa", "/all", "/tw"])
                self.assertIsNone(kwargs["env"])
                verify(args[-1])
            self.assertTrue(kwargs["capture_output"] and kwargs["check"])
            if stage and stage == fail:
                # SignTool returns 2 for warnings, including a missing timestamp.
                code = 2 if system == "Windows" and stage == "verify" else 1
                raise subprocess.CalledProcessError(code, [*args, CANARY], CANARY.encode(), CANARY.encode())
            return subprocess.CompletedProcess(args, 0, stdout)

        with (
            patch("release_signing.windows_signtool", return_value=signtool),
            patch("release_signing.subprocess.run", side_effect=run),
        ):
            yield

    def fixture_credentials(self, system):
        if system == "Darwin":
            credentials = dict.fromkeys(release_signing.MAC_SECRETS, CANARY)
            for name in ("TRACTION_MACOS_CERT_P12_BASE64", "TRACTION_MACOS_NOTARY_KEY_P8_BASE64"):
                credentials[name] = base64.b64encode(CANARY.encode()).decode()
            return credentials
        return dict.fromkeys(release_signing.WINDOWS_SECRETS, CANARY)

    def test_configured_signing_verifies_the_exact_packaged_executables(self):
        for system, state, verifier in (
            ("Darwin", "developer_id_notarized", "codesign"), ("Windows", "authenticode_verified", "signtool"),
        ):
            with self.subTest(system=system), self.fake_native_tools(system):
                checksums, evidence = self.package_fixture(system, self.fixture_credentials(system))
                self.check_packaged_bytes(system, checksums, b"|signed")
                self.assertEqual(evidence["platform_signing"], state)
                self.assertEqual(evidence["platform_verification"], {
                    "tool": verifier, "result": "passed", "executables": self.verified,
                })
                self.assertEqual(self.verified, shipped_executables(system))
                self.assertNotIn(CANARY, json.dumps(evidence))
                if system == "Darwin":
                    self.assertTrue(self.keychain_deleted)
                    self.assertEqual(evidence["notarization"], {"status": "Accepted", "submission_id": SUBMISSION})
                else:
                    self.assertNotIn("notarization", evidence)

    def test_signing_notarization_and_verification_failures_leave_no_archives(self):
        for system, stage, message in (
            ("Darwin", "sign", "Developer ID signing"),
            ("Darwin", "notarize", "Apple notarization submission"),
            ("Darwin", "verify", "Developer ID and notarization verification"),
            ("Windows", "sign", "Authenticode signing"),
            ("Windows", "verify", "Authenticode verification"),
        ):
            with self.subTest(system=system, stage=stage), self.fake_native_tools(system, fail=stage):
                with self.assertRaisesRegex(release_signing.SigningError, message) as error:
                    self.package_fixture(system, self.fixture_credentials(system))
                self.assertEqual(list(self.output.iterdir()), [])
                self.assertNotIn(CANARY, str(error.exception))
                if system == "Darwin":
                    self.assertTrue(self.keychain_deleted)

    def test_notarization_requires_an_accepted_submission_even_if_the_tool_succeeds(self):
        for response in (b"not json", b'{"status":"Accepted"}', json.dumps({"status": "Invalid", "id": SUBMISSION}).encode()):
            with self.subTest(response=response), self.fake_native_tools("Darwin", notary=response):
                with self.assertRaisesRegex(release_signing.SigningError, "Apple notarization"):
                    self.package_fixture("Darwin", self.fixture_credentials("Darwin"))
                self.assertEqual(self.verified, [])
                self.assertEqual(list(self.output.iterdir()), [])

    def test_invalid_base64_does_not_fall_back_to_unsigned_packaging(self):
        credentials = self.fixture_credentials("Darwin")
        name = "TRACTION_MACOS_CERT_P12_BASE64"
        credentials[name] = CANARY
        with patch("release_signing.subprocess.run") as native:
            with self.assertRaisesRegex(release_signing.SigningError, name) as error:
                self.package_fixture("Darwin", credentials)
            self.assertNotIn(CANARY, str(error.exception))
            self.assertEqual(list(self.output.iterdir()), [])
            native.assert_not_called()

    @unittest.skipUnless(platform.system() == "Darwin", "requires native codesign")
    def test_native_codesign_rejects_a_binary_without_a_developer_id_signature(self):
        with tempfile.TemporaryDirectory() as work:
            binary = Path(work) / "traction"
            shutil.copyfile("/usr/bin/true", binary)
            with self.assertRaisesRegex(release_signing.SigningError, "Developer ID and notarization verification"):
                release_signing.verify_macos(binary)

    @unittest.skipUnless(platform.system() == "Windows", "requires native SignTool")
    def test_native_signtool_rejects_an_unsigned_file(self):
        with tempfile.TemporaryDirectory() as work:
            binary = Path(work) / "traction.exe"
            binary.write_bytes(b"unsigned fixture")
            with self.assertRaisesRegex(release_signing.SigningError, "Authenticode verification"):
                release_signing.verify_windows(release_signing.windows_signtool(), binary)


if __name__ == "__main__":
    unittest.main()
