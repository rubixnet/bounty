# Traction release archives

The [Release workflow](../.github/workflows/release.yml) builds these targets on native GitHub-hosted runners, one at a time.

| Target | End-user archive |
| --- | --- |
| macOS Apple Silicon | `traction-vVERSION-aarch64-apple-darwin.tar.gz` |
| macOS Intel | `traction-vVERSION-x86_64-apple-darwin.tar.gz` |
| Linux x64 | `traction-vVERSION-x86_64-unknown-linux-gnu.tar.gz` |
| Windows x64 | `traction-vVERSION-x86_64-pc-windows-msvc.zip` |

Each archive includes `traction`, the compatible `traction-daemon` executable, the separate `traction-tray` executable, the AGPLv3 license, notices, and a revision-specific source offer. On Windows, executable names end in `.exe`. The `traction` and `traction-daemon` files contain the same executable. On Linux, the Tray Helper uses GTK 3 and Ayatana AppIndicator libraries. See the deployment guide for the separate `traction-server-vVERSION-<target>` archives. [Server deployment](deploy.md)

## Corresponding source

Download `traction-source-<full-commit>.tar.gz` from the same release as the binaries. Use the filename in `release.json` and verify its hash against the signed `SHA256SUMS`. The bundle includes the tracked source, build and installer scripts, both Cargo lockfiles, vendored Rust dependencies with their notices, and the npm lockfile. See the [source distribution policy](source-distribution.md) for the web dependency source references and notices.

## Verify before unpacking

Download your archive, `SHA256SUMS`, `SHA256SUMS.asc`, `traction-release-key.gpg` and `release.json` from the same Traction GitHub Release. Verify the detached OpenPGP signature before checking hashes or running an installer. Compare the full primary key fingerprint with the fingerprint published independently by the maintainers. The key file must show exactly one primary key and its fingerprint must match. On Linux, macOS or Windows with GnuPG installed, run these commands from the download directory.

```sh
gpg --show-keys --with-fingerprint traction-release-key.gpg
gpgv --keyring ./traction-release-key.gpg SHA256SUMS.asc SHA256SUMS
```

Continue only after the fingerprint matches and `gpgv` exits successfully. Check that `release.json` identifies the version and source commit you intend to use. The signed manifest covers the client and server archives for all four targets, the source archive, installers, Homebrew cask, license and notices, and `release.json`. The release metadata records the version, tag, source commit, target architecture and authenticated CLI smoke result.

On macOS or Linux, set `archive` to the downloaded filename. This verifies both files before opening the archive.

```sh
archive=traction-v0.1.0-aarch64-apple-darwin.tar.gz
awk -v archive="$archive" '
  $2 == archive || $2 == "release.json" { print; seen[$2]++ }
  END { if (seen[archive] != 1 || seen["release.json"] != 1) exit 1 }
' SHA256SUMS > selected.sha256 &&
  shasum -a 256 --check selected.sha256 &&
  mkdir traction-unpacked &&
  tar -xzf "$archive" -C traction-unpacked
```

On Windows, run the equivalent check in PowerShell.

```powershell
$archive = 'traction-v0.1.0-x86_64-pc-windows-msvc.zip'
$sums = Get-Content -LiteralPath SHA256SUMS -ErrorAction Stop
foreach ($file in @($archive, 'release.json')) {
    $pattern = '^([A-Fa-f0-9]{64})  ' + [regex]::Escape($file) + '$'
    $entry = @($sums | Select-String -Pattern $pattern)
    if ($entry.Count -ne 1) { throw "Expected one SHA-256 entry for $file" }
    $expected = $entry[0].Matches[0].Groups[1].Value
    $actual = (Get-FileHash -LiteralPath $file -Algorithm SHA256 -ErrorAction Stop).Hash
    if ($actual -ne $expected) { throw "SHA-256 mismatch for $file" }
}
Expand-Archive -LiteralPath $archive -DestinationPath traction-unpacked
```

From the unpacked directory, run `./traction-daemon` in one terminal and `./traction pause-status` in another. On Windows, use `.\traction-daemon.exe` and `.\traction.exe pause-status`. A fresh daemon replies `Tracking`. Run `traction --version` to print the packaged version without starting the daemon.

## Install on Linux x64

Run this as your regular user. Replace both occurrences of `v0.1.0` with the same published tag to select another release. The bootstrap uses `curl`, GNU `tar`, and `sha256sum` to check the versioned archive before unpacking it.

```sh
curl -fsSL https://github.com/rubixnet/bounty/releases/download/v0.1.0/install-linux.sh | sh -s -- v0.1.0
```

The installer places `traction`, `traction-daemon`, and `traction-tray` in `~/.local/bin`. It enables the systemd user service and registers the Tray Helper with XDG desktop autostart. It also starts the Tray Helper in a running graphical session if GTK 3 and Ayatana AppIndicator are available. On a machine with no active systemd user manager, the installer starts the daemon directly for the current session and leaves the user unit enabled for the next systemd login. The installed daemon continues tracking in headless and reduced-telemetry environments.

Reopen your terminal and restart any detected Claude Code or OpenCode sessions to pick up their integration. Codex rollouts are discovered by the daemon. Check startup with `~/.local/bin/traction pause-status`. A clean installation starts unpaired and leaves Visual Proof Mode off. Use `~/.local/bin/traction login` when you want to pair.

The owner-only receipt at `~/.traction/install-linux.json` records installed binaries, login entries, and managed configuration fragments. It stores fingerprints of the managed fragments and tracks whether each was created, pre-existing, or modified. The Claude settings backup is recorded by path without its contents or fingerprint. Re-running the same archive leaves the configured entries in place. Use the same installer command with the newer version tag to upgrade a packaged install.

The release workflow runs the same shell pipeline for a fresh Linux x64 user against the exact assembled artifacts. Its `linux-install-<revision>` artifact records elapsed time from invocation to authenticated HTTP health, the 15-second target, and download conditions. The test measures a cold client fetching from a loopback mirror. Public GitHub download latency depends on the user's network.

## Install on macOS

Run this in Terminal as your regular user. Replace both occurrences of `v0.1.0` with the same published tag to select another release.

```sh
curl -fsSL https://github.com/rubixnet/bounty/releases/download/v0.1.0/install-macos.sh | sh -s -- v0.1.0
```

The bootstrap selects Apple Silicon or Intel and verifies that archive against the tagged release's `SHA256SUMS` before extraction. On Apple Silicon it also selects the native archive from a Rosetta shell. It installs `traction`, `traction-daemon`, and `traction-tray` in `~/.local/bin` and registers the daemon and Tray Helper under `~/Library/LaunchAgents`. It waits for authenticated daemon health and starts the Tray Helper in a logged-in desktop session. From a session without a GUI it starts the daemon directly and leaves the Tray Helper registered for GUI login.

Reopen your terminal and restart detected Claude Code and OpenCode sessions to pick up the integrations. The daemon discovers Codex rollouts without changing Codex configuration. Run `~/.local/bin/traction pause-status` to check the daemon. Pairing is initiated with `~/.local/bin/traction login`. Passive tracking uses reduced telemetry on macOS and leaves Visual Proof Mode off on a fresh install. Traction requests Screen Recording access only when you explicitly enable Visual Proof Mode.

macOS can show a background-item notification when LaunchAgents are registered. Gatekeeper can display an approval or block when opening downloaded software, depending on quarantine, native signing and local policy. Releases with `platform_signing: not_performed` have passed checksum verification and may carry ad hoc signatures. The installer leaves macOS security settings and quarantine controls in place. [Login items and background tasks](https://support.apple.com/en-mn/guide/deployment/depdca572563/1/web/1.0) · [Gatekeeper alerts](https://support.apple.com/en-us/102445)

The owner-only receipt at `~/.traction/install-macos.json` records the binaries, LaunchAgents and managed Harness and shell fragments. Rerunning the same release preserves the existing device identity and reuses running LaunchAgents. Use the same installer command with the newer version tag to upgrade a packaged install.

The release workflow runs the published shell pipeline twice in an isolated home on each native macOS architecture before publication. The `macos-install-<target>-<revision>` artifacts report elapsed time from invocation to authenticated HTTP health, the 15-second target, signing state and download conditions. These measurements use fresh client staging and a loopback mirror of the assembled assets on a warm runner disk. They exclude GitHub network latency and interactive Gatekeeper approval time. The same check can be run on a logged-in Mac with no Traction jobs loaded.

```sh
python3 scripts/test_macos_install.py /path/to/assembled-release /tmp/macos-install.json
```

## Install with Homebrew on macOS

With Homebrew already installed and on your PATH, run this as your regular user on Apple Silicon or Intel. Use the same published tag in both places.

```sh
curl -fsSL https://github.com/rubixnet/bounty/releases/download/v0.1.0/install-homebrew.sh | sh -s -- v0.1.0
```

The installer verifies the release's cask against `SHA256SUMS` and registers it in the local `rubixnet/traction` tap. The cask pins the version and both archive checksums. Homebrew chooses the archive for its architecture, verifies it before installing and links `traction`, `traction-daemon` and `traction-tray` into its prefix. The installer then runs the per-user setup and checks authenticated daemon health. The LaunchAgents, Harness support, Pairing and Visual Proof Mode behave as described for the macOS shell installer. Run `traction pause-status` to check tracking. Gatekeeper may pause or block first launch of checksum-only executables. [Gatekeeper alerts](https://support.apple.com/en-us/102445)

The owner-only receipt at `~/.traction/install-homebrew.json` records the Homebrew package and Traction's per-user additions. The standard [uninstall command](#remove-traction) cleans up the user's setup and delegates package removal to Homebrew. With the local tap still registered, you can reinstall with `brew install --cask rubixnet/traction/traction` followed by `traction install homebrew`. To remove the local cask definition, run `brew untap rubixnet/traction` after uninstalling.

The release workflow exercises the published command and removal sequence in an isolated Homebrew prefix on each native architecture. The `homebrew-install-<target>-<revision>` artifacts record seconds from invocation to authenticated HTTP health and compare them with the 15-second target. Homebrew is already available, its API metadata is warm and the package cache is cold. The loopback mirror excludes GitHub network latency. For checksum-only builds the test clears quarantine on the verified executables inside the isolated prefix so that timing excludes interactive Gatekeeper approval. The published installer follows normal macOS Gatekeeper policy. To reproduce on a logged-in Mac with Homebrew and no Traction jobs loaded, run the lifecycle test against assembled assets.

```sh
python3 scripts/test_homebrew_install.py /path/to/assembled-release /tmp/homebrew-install.json
```

## Install on Windows x64

Run this in PowerShell as your regular user. Set `$tag` to the published release you want to install.

```powershell
$tag = 'v0.1.0'; $setup = Invoke-WebRequest -UseBasicParsing "https://github.com/rubixnet/bounty/releases/download/$tag/install-windows.ps1" -ErrorAction Stop; & ([scriptblock]::Create([Text.Encoding]::UTF8.GetString($setup.RawContentStream.ToArray()))) $tag
```

The bootstrap checks the versioned ZIP against `SHA256SUMS` before extracting or running the executables. It installs `traction.exe`, `traction-daemon.exe` and `traction-tray.exe` under `%USERPROFILE%\.local\bin`. It registers the daemon and Tray Helper under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, starts the daemon immediately and waits for authenticated loopback health. The Tray Helper starts in a session with a Windows desktop shell. In a headless session its login item makes it available at the next desktop login.

Reopen your terminal and restart detected Claude Code and OpenCode sessions to pick up the per-user `TRACTION_TOKEN` environment setting. The daemon discovers Codex rollouts through its existing tailer. Check tracking with `& "$env:USERPROFILE\.local\bin\traction.exe" pause-status`. A fresh install is unpaired and leaves Visual Proof Mode off. Pair with `& "$env:USERPROFILE\.local\bin\traction.exe" login --server <url>`.

The owner-only receipt at `%USERPROFILE%\.traction\install-windows.json` records the three binaries, the named HKCU values, Claude's Traction hooks and backup, OpenCode's plugin file, the Harness command files and any token blocks in existing shell profiles. It fingerprints the managed fragments and records whether each was created, pre-existing or modified. The receipt contains the backup path and omits its contents. A rerun reuses a healthy daemon and preserves user registry values and edited configuration. Use the same installer command with the newer version tag to upgrade a packaged install.

The release workflow uses a new standard Windows account with spaces in its profile path and publishes a `windows-install-<revision>` timing report. It measures the one-liner from PowerShell launch to authenticated HTTP health with fresh download staging, the exact assembled assets on a loopback HTTP mirror and a warm runner disk. The report compares the elapsed time with 15 seconds and records whether a desktop shell was available for the Tray Helper. Public download time also depends on the user's connection. For desktop evidence, run the same test on a disposable standard account with a space in its profile path, signed into the Windows desktop.

```powershell
python scripts/test_windows_install.py C:\path\to\assembled-release C:\path\to\windows-install.json
```

## Upgrade and recovery

Rerun the versioned shell, PowerShell or Homebrew installer from the channel that owns your current package. Supply the new release tag in both the download URL and the command argument. The Homebrew bootstrap coordinates the upgrade and asks Homebrew to switch the cask and its links.

The installer verifies the incoming package before shutting down the daemon. It waits for the writer and daemon lock, stops the Tray Helper, and saves a recovery point before the incoming daemon can migrate SQLite. The snapshot includes SQLite and WAL, the Device Signing Key, Pairing, and the encrypted Vault. Exports and the user's Harness and shell configuration stay in place. Existing installs with no receipt can be adopted when the package and login entries establish ownership.

A failed authenticated health check restores the previous package and local state, then starts it again. If the installer is interrupted, rerun the same channel's installer to recover and retry. The owner-only recovery state in `~/.traction/release-upgrade` (or `%USERPROFILE%\.traction\release-upgrade` on Windows) contains private device data. Keep it in place until recovery finishes.

Early Windows builds without cooperative shutdown must already be stopped gracefully before their executables can be replaced. During an upgrade the installer waits for a confirmed flush and leaves an older headless daemon running if it cannot request that shutdown.

## Remove Traction

Run these commands as the user who installed Traction.

```sh
traction uninstall --dry-run
traction uninstall
```

The preview lists what the installer receipt proves Traction owns and what needs manual review. Removal waits for the running daemon to confirm its writer flushed, stops the Tray Helper, disables owned login entries and removes verified software and integrations. If an older daemon cannot confirm a flush, stop it gracefully before retrying. For a custom installation, pass `--data-dir <path>` to both commands and add `--port <n>` if its daemon uses a custom port.

The command keeps SQLite history, the Vault, device keys, Pairing, exports and the Claude Code settings backup. It keeps edited or pre-existing entries, including manually configured OpenCode JSON registrations. Earlier standalone installers did not record ownership, so review any legacy entries reported by the preview. Rerun the same command after an interruption. If the installed command has already disappeared, you can run it from a verified unpacked release archive. Reinstall to resume with the same identity and history.

### Erase local data during uninstall

Run the preview first. Use the absolute path to the actual data directory for a custom installation. The purge refuses symlinks, Windows junctions and Project directories.

```sh
traction uninstall --dry-run --purge-local
traction uninstall --purge-local
```

Type `PURGE` at the prompt to permanently remove verified SQLite history and WAL files, the Vault and its key, device keys, local Pairing credentials and generated settings. Press Enter to cancel. Missing or incorrect confirmation cancels the entire uninstall before shutdown. The server account, device enrollment and submitted data stay on the server. Reinstalling after a purge creates a new local identity.

To include exports, add `--purge-exports` to both commands and type `PURGE INCLUDING EXPORTS`. This covers only unchanged exports Traction recorded directly under the data directory’s `exports/` folder. Copies elsewhere, user files, lock files and Project folders stay in place. If you keep exports, you can use the same flags later from a verified unpacked release.

Traction records ownership evidence in the owner-only `local-ownership.json`. After shutdown it checks a private copy of the database against the device’s public key and authenticates encrypted Frames against their Frame Records. It keeps unverified files, including an empty WAL or a shared index without a WAL. If Frame candidates remain and the database is missing, Traction keeps the Vault key. Restore the matching database or move the remaining Frames to safety before retrying.

If removal fails, resolve the reported issue and repeat the preview and confirmation with the same flags. Traction keeps its ownership record until it finishes removing the software and installer receipt. If the installed command is already gone, run it from a verified unpacked release. Retrying cannot restore erased files. Older installations without ownership evidence may require manual cleanup.

## Release evidence

A manual Release dispatch produces candidate evidence in Actions. Publication requires a matching `vVERSION` tag on a commit reachable from `origin/main` and the full evidence gate. Each job verifies the end-user archive before extraction and runs both executable names from the archive against an isolated temporary profile. It drives Device Pause over authenticated loopback HTTP, runs the community Adapter example through `traction ingest` and HTTP, and checks SQLite for one routed row per event ID. The workflow verifies every archive again after gathering all four native results and before publication. The Actions summary and `release.json` retain each target's OS, OS version, architecture, packaged version and source commit. [Open Traction Ingestion Spec v1](open-ingestion.md)

Official releases require the detached `SHA256SUMS.asc` signature, Developer ID signing and Apple notarization on both macOS targets, and Authenticode signing on Windows. Linux archive authenticity is covered by the same signed manifest and its native `platform_signing` field is `not_applicable`. `release.json` reports `developer_id_notarized` with Apple's accepted submission ID on macOS and `authenticode_verified` on Windows. Each signed native target records the verification tool and all four verified executable names in `platform_verification`.

Official builds also require `TRACTION_CI_SIGNING_SEED`. The resulting `daemon_build_provenance` records the embedded Ed25519 statement over the version, source commit and target triple. [Device build provenance](deploy.md#7-build-provenance-soft)

## Configure release signing

The workflow recognizes stable `vX.Y.Z` and beta `vX.Y.Z-beta.N` tags, with a positive beta number and canonical decimal components. The tag must match the Cargo workspace version and name a commit on `origin/main`. The beta uses `--prerelease --latest=false`. Every signed distribution requires CI-signed build statements and an OpenPGP detached signature over `SHA256SUMS`. The beta records `not_performed` for macOS and Windows native signing and `not_applicable` for Linux. Expect OS approval prompts or policy blocks on some Macs and Windows devices. Stable additionally requires both macOS architectures to pass Developer ID signing and notarization and Windows to pass Authenticode verification.

Protect `main` and enable an active tag ruleset for `v*` in the official repository. Restrict tag creation, updates and deletion to authorized release maintainers. Configure these Actions environments with required reviewers, restricted deployment refs and administrative bypass disabled. Allow the protected `main` branch in the two signing environments for signed rehearsals. Allow only the protected release tag pattern in the publication environment.

| Environment | Settings |
| --- | --- |
| `release-build` | `TRACTION_CI_SIGNING_SEED` as an environment secret. Add the native platform secrets below when enabling stable releases. |
| `release-manifest` | `TRACTION_RELEASE_GPG_PRIVATE_KEY_BASE64` as an environment secret. |
| `release-publish` | Release approval. |
| `release-rehearsal` | Unsigned branch rehearsal with empty credentials. |

Keep private signing materials out of repository- and organization-wide Actions secrets. Configure the **public** `TRACTION_CI_SIGNING_PUBLIC_KEY` (lowercase Ed25519 verifying key hex) and `TRACTION_RELEASE_GPG_FINGERPRINT` (uppercase 40-character OpenPGP primary fingerprint) as repository variables. An authorized custodian provisions the unattended key and distributes its fingerprint independently, for example in reviewed release documentation on `main`. The assembly and publication jobs verify signatures against the pinned public identities. The publication job also fetches the tag again, checks the commit and validates all 17 manifest hashes. [GitHub deployment environment controls](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments)

### macOS

1. Have the Apple Developer Program Account Holder issue a Developer ID Application certificate. Import it into the keychain that holds the private key from the certificate request. Export exactly one Developer ID Application identity with its private key as a password-protected PKCS#12 file. Xcode or Keychain Access can export this identity. [Create a Developer ID certificate](https://developer.apple.com/help/account/certificates/create-developer-id-certificates) · [Export the signing identity](https://developer.apple.com/documentation/Xcode/sharing-your-teams-signing-certificates)
2. In App Store Connect, the Account Holder requests API access if the team needs it. An Admin creates a **Team Key** under **Users and Access → Integrations → App Store Connect API → Team Keys** for the same team. Use the Developer role for notarization. Download the `.p8` key and save the key ID and issuer ID. [App Store Connect API access](https://developer.apple.com/help/app-store-connect/get-started/app-store-connect-api) · [Create a team API key](https://developer.apple.com/documentation/AppStoreConnectAPI/creating-api-keys-for-app-store-connect-api)
3. Add all five secrets. To encode a file as a single line, use `openssl base64 -A -in FILE` in a private session and store its output as the corresponding secret.

| Secret | Value |
| --- | --- |
| `TRACTION_MACOS_CERT_P12_BASE64` | Single-line base64 of the `.p12` Developer ID Application identity with its private key |
| `TRACTION_MACOS_CERT_PASSWORD` | PKCS#12 export password |
| `TRACTION_MACOS_NOTARY_KEY_P8_BASE64` | Single-line base64 of the App Store Connect `.p8` team private key file |
| `TRACTION_MACOS_NOTARY_KEY_ID` | Key ID from App Store Connect, typically 10 alphanumeric characters |
| `TRACTION_MACOS_NOTARY_ISSUER_ID` | App Store Connect Issuer ID UUID |

The workflow signs with Hardened Runtime and a secure timestamp using a temporary keychain. It submits the signed binaries in a temporary ZIP and waits for Apple's acceptance. The published `.tar.gz` archives carry those same executable bytes. Apple serves tickets for standalone binaries online because standalone binaries cannot carry stapled tickets. [Apple notarization workflow](https://developer.apple.com/documentation/Security/customizing-the-notarization-workflow)

### Windows

1. Create an Azure Artifact Signing account, complete public identity validation, and create a **Public Trust** certificate profile. The setup operator needs Contributor access to create the resources and Artifact Signing Identity Verifier access to submit identity validation. Use the account's regional HTTPS endpoint. [Artifact Signing setup](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) · [Roles and permissions](https://learn.microsoft.com/en-us/azure/artifact-signing/concept-resources-roles)
2. Create a Microsoft Entra app registration with a client secret. Use an Azure operator with `Microsoft.Authorization/roleAssignments/write` at the certificate-profile scope to assign **Artifact Signing Certificate Profile Signer** to the service principal. Store the client secret's **Value** when it is created. [Grant signing access](https://learn.microsoft.com/en-us/azure/artifact-signing/tutorial-assign-roles) · [Configure service principal authentication](https://learn.microsoft.com/en-us/azure/artifact-signing/faq)
3. Add all six secrets.

| Secret | Value |
| --- | --- |
| `TRACTION_WINDOWS_TENANT_ID` | Entra Directory (tenant) ID UUID |
| `TRACTION_WINDOWS_CLIENT_ID` | Entra Application (client) ID UUID |
| `TRACTION_WINDOWS_CLIENT_SECRET` | Entra client secret value |
| `TRACTION_WINDOWS_SIGNING_ENDPOINT` | Regional origin, for example `https://eus.codesigning.azure.net` |
| `TRACTION_WINDOWS_SIGNING_ACCOUNT` | Artifact Signing account name |
| `TRACTION_WINDOWS_CERTIFICATE_PROFILE` | Public Trust certificate profile name |

The Windows job installs the pinned Microsoft Artifact Signing client from NuGet only when configured. For a local signed build, use `nuget.exe`, the x64 .NET 10 runtime required by the pinned client and x64 SignTool from a supported Windows SDK (10.0.22621.755 or newer). SignTool applies SHA-256 Authenticode signatures and RFC 3161 timestamps to the executables in both ZIPs. The verification step uses Windows Authenticode policy and requires timestamps. [Microsoft SignTool integration](https://learn.microsoft.com/en-us/azure/artifact-signing/how-to-signing-integrations) · [Pinned signing client](https://www.nuget.org/packages/Microsoft.ArtifactSigning.Client/1.0.151)

### Activate and verify

1. Run **Release → Run workflow** from protected `main` at the exact candidate revision with `allow_unsigned` cleared. This uploads an Actions artifact for inspection. Use the Actions summary or verified `release.json` to confirm the expected state and all four executable checks per enabled target. For a stable candidate, confirm `notarization.status` is `Accepted` on both architectures. For a beta, confirm the recorded native signing status and verify the CI-signed provenance and OpenPGP manifest. Keep the run link and its `release.json` as revision-specific evidence.
2. Verify `SHA256SUMS.asc` and check the hashes before unpacking both the client and server archives. For stable releases, repeat native verification on the unpacked files. On macOS, the following check requires online access to Apple's notarization service. Set the team ID to the 10-character ID of the expected publisher.

   ```sh
   team=YOURTEAMID
   requirement='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and notarized'
   for file in ./client/traction ./client/traction-daemon ./client/traction-tray ./server/traction-server; do
     codesign --verify --strict --check-notarization \
       -R "=$requirement and certificate leaf[subject.OU] = \"$team\"" "$file" || exit 1
   done
   ```

   On Windows, run from a PowerShell session with Windows SDK SignTool on `PATH`. Check the publisher printed for each executable against the expected identity.

   ```powershell
   foreach ($file in @('.\client\traction.exe', '.\client\traction-daemon.exe',
                        '.\client\traction-tray.exe', '.\server\traction-server.exe')) {
       signtool verify /pa /all /tw /v $file
       if ($LASTEXITCODE -ne 0) { throw "Signature verification failed for $file" }
   }
   ```

3. Once the dispatch passes and the release commit is on `main`, publish through the matching `vVERSION` tag on that commit. The tag run builds and verifies its own artifacts. Keep credential values in Actions secrets and trusted signing sessions. CI failures report the failed stage and exit code. For an Apple rejection with a submission ID, obtain the submission log using `xcrun notarytool log` with your notary credentials in a private session. For Windows, check the account region, profile role assignment and client secret expiry in Azure.

## Local release check

### Run and verify a release candidate

From the reviewed checkout after its branch has been pushed, dispatch Release from that branch. The workflow reuses the CI verification matrix, including Idle Budget, and exercises the assembled archive bytes with the Linux shell, both macOS shell and Homebrew architectures, and Windows PowerShell installers. Each upgrade starts from the explicitly identified `0.0.0` fixture built from the same revision. The six reports contain authenticated Doctor results, archive hashes, signing and provenance state, and cold-install seconds against 15 seconds. Idle Budget reports contain separate daemon and Tray Helper measurements. Only the daemon has an Idle Budget threshold.

```sh
repo=rubixnet/bounty
branch=$(git branch --show-current)
revision=$(git rev-parse HEAD)
gh workflow run release.yml -R "$repo" --ref "$branch" -f allow_unsigned=true
gh run list -R "$repo" --workflow release.yml --event workflow_dispatch --commit "$revision" \
  --limit 5 --json databaseId,headSha,conclusion,url
```

Use the dispatch's run ID from the list and verify the full commit before downloading. Run the verifier with Python 3.12 or later from the same checkout.

```sh
run=YOUR_RUN_ID
test "$(gh run view "$run" -R "$repo" --json headSha --jq .headSha)" = "$revision"
gh run watch "$run" -R "$repo" --exit-status
evidence_dir=$(mktemp -d)
gh run download "$run" -R "$repo" --pattern "*-$revision" --dir "$evidence_dir"
python3 scripts/release_evidence.py verify all "$revision" "$evidence_dir" "$evidence_dir/verified.json"
```

Use a signed rehearsal on protected `main` before tagging. A checksum-only rehearsal establishes installer and archive coverage. Publication requires the signed run and separate approval. Dispatch measures downloads through local mirrors and verifies the source and installer links against assembled release assets. GitHub download latency, interactive Gatekeeper approval and production provider credentials are outside that run. The Windows installer reports whether its standard-user session had a desktop shell. A 15-second overrun remains visible in the timing report. A missing proof, hash mismatch or failing required check fails the gate.

### Owner sequence for the December 24 candidate

After approval, review the exact working-tree changes with
`git diff --check` and `git diff --binary`. Include only the reviewed
paths in the candidate commit. An approved push to `step-6` starts CI.

```sh
repo=rubixnet/bounty
revision=$(git rev-parse HEAD)
git push origin HEAD:step-6
gh run list -R "$repo" --workflow ci.yml --branch step-6 --commit "$revision"
gh workflow run load.yml -R "$repo" --ref step-6 -f db_max_connections=32
gh run list -R "$repo" --workflow load.yml --branch step-6 --commit "$revision"
```

For each run, check its full SHA before watching it. For the CI run,
require 15 successes including the aggregate. For Load, require all four
100, 200, 400 and 765 offered req/s reports and retain their hashes.
Capture the unsigned branch installer rehearsal and verify all receipts
with the command above. This establishes the same-revision prepublication
coverage for four target builds, six installer runs, three OS Idle Budget
reports, source and license, and rendered links.

```sh
test "$(gh run view "$ci_run" -R "$repo" --json headSha --jq .headSha)" = "$revision"
gh run watch "$ci_run" -R "$repo" --exit-status
gh run view "$ci_run" -R "$repo" --json jobs \
  --jq '(.jobs | length) == 15 and all(.jobs[]; .conclusion == "success")' | grep -x true
test "$(gh run view "$load_run" -R "$repo" --json headSha --jq .headSha)" = "$revision"
gh run watch "$load_run" -R "$repo" --exit-status
```

After a later approved merge, recheck the actual `main` commit and repeat
evidence for any changed SHA. With the release protections and keys in
place, rehearse the signed path before creating a tag. Verify its
manifest with the independently published fingerprint and inspect all
matching receipts. The later authorized tag run performs its own
verification and publishes the beta as a prerelease. From the exact
published checkout, set the independently verified
`TRACTION_RELEASE_GPG_FINGERPRINT` and run `npm run build:release -w apps/web`
before deploying the web app. Human sign-off and the [priced host gate](deploy.md#10-verify-capacity-and-the-hosting-ceiling)
remain separate from these automation checks.

To reproduce the release check from source on a native target, use Python 3.12 or later and the pinned Rust toolchain. Install the applicable native build dependencies first. Give the build a new output directory outside the checkout.

```sh
python3 scripts/release.py build aarch64-apple-darwin /tmp/traction-target-release
```

Local evidence marks a dirty checkout explicitly. CI requires a clean checkout to report the exact corresponding revision.

## Configure additional Codex homes

The daemon keeps its primary Codex home from `CODEX_HOME`, the optional profile configuration, or the default `~/.codex`, in that order. To keep extra homes at login and across upgrades on macOS, Windows and Linux, create `codex-homes.json` in the Traction data directory. The normal profile uses `~/.traction`. Supply absolute paths and limit file access to your user. An omitted `primary` leaves the usual primary selection in effect. This example enrolls two extra homes.

```json
{
  "extra": ["/absolute/path/Codex research", "/absolute/path/Codex sandbox"]
}
```

On Windows, use JSON escapes such as `"D:\\Work\\Codex sandbox"`. The environment variable `TRACTION_CODEX_EXTRA_HOMES` overrides the extra list for a process when present. Use the operating system path-list separator, a colon on Unix or a semicolon on Windows. An empty value clears the extra list for that invocation. Use the JSON file when the login manager does not inherit your shell environment. Restart Traction with its usual user service after editing the file. The user-owned configuration is retained across upgrades and uninstall.

Traction enrolls an explicit source at the end of existing logs. It resumes enrolled sources independently after a restart. Keep the original primary and its Traction data directory to retain its historical cursor and identity. Profile configuration applies to Traction only. A fresh profile starts unpaired with Visual Proof Mode off. Device Pause applies to every source.

## Diagnose an installation

Run `traction doctor` for a shareable report or `traction doctor --json` for the same checks in a versioned JSON report. Both formats include a status, a reason code and guidance for each check. Exit status 0 means the checks are healthy or informational, 1 means a check needs attention, and 2 means the command arguments are invalid.

Doctor checks the authenticated Local Ingestion Bus, per-user login entries, the configured Tray Helper, Claude Code hooks, the OpenCode plugin, and the Codex and fallback workers. It also reports the Telemetry Tier, Visual Proof Mode and capture capability, local Pairing credentials, and the daemon's most recent local sync state. An unpaired device, absent optional Harnesses, Visual Proof Mode being off, supported reductions in telemetry, and a locally buffered upload are informational.

The command works offline and leaves the profile untouched. It queries only the local daemon, and its report omits paths, account names, tokens and work content. The numbered Codex rows distinguish discovered, duplicate and unsafe entries. Each row reports watch state and whether the current process has mapped any activity. `last_processed_ms` is a local processing timestamp, rather than an assertion of time worked or of durable settlement. A watching worker without processed records reports `no_evidence_yet`. An unavailable worker without evidence reports `pending`. If the daemon cannot answer, doctor still checks the local installation files and reports live worker state as unchecked. Use `traction doctor --help` for overrides when diagnosing a non-default profile or listener.


### Investigate unexpectedly low hours

First check the installed version, listener, login registration, Device Pause
and the live per-source Doctor rows. Compare the active intervals against
daemon runs and pause spans. Check that the right Codex home is present,
that the Project was resolved and included, and that a Git worktree alias did
not move activity to another display name. Record the Telemetry Tier.
Unsupported foreground or input data can limit Human Active Time and
Struggle Credit. A recent turn or prompt count shows adapter activity.
Use finalized Work Buckets to measure time.

Use an isolated test profile for automated checks. For an authorized live
measurement, record a short five-minute session and a longer multi-Project
session with start and end in UTC and the local time zone. Include any
midnight crossing and Project switches. After about 20 minutes verify the
actual cursor, then inspect the same minute-aligned half-open interval
`[from_ms, to_ms)` in the local store and the viewer. Open only the Traction
database in read-only mode. This query accepts bounds supplied as SQLite
parameters and verifies the finalized extent per Ruleset.

```sql
SELECT ruleset_id, finalized_through_ms FROM rollup_cursor;
SELECT b.project_id, count(*) AS buckets,
       sum(b.human_active_sec) AS human_active_sec,
       sum(b.agent_compute_sec) AS agent_compute_sec,
       sum(b.idle_autonomous_sec) AS unverified_autonomous_sec,
       sum(b.struggle_credit_sec) AS struggle_credit_sec
FROM work_bucket b JOIN rollup_cursor r USING (ruleset_id)
WHERE b.minute_start_ms >= :from_ms AND b.minute_start_ms < :to_ms
  AND b.minute_start_ms < r.finalized_through_ms
GROUP BY b.project_id;
```

The table key identifies one sealed row per Project, minute and Ruleset.
Check for duplicate ruleset coverage of any Project-minute before summing
across a migration. Resolve Project aliases for display. Use the dashboard's
per-Project seconds after sync, accounting for its cumulative period and
any multi-device overlap adjustment. For a bounded comparison use a clean
single-device fixture with all its activity inside the interval. Keep the
four measures separate. Unverified Autonomous Time is included in Agent
Compute Time. Inspect any mismatch in the cursor, device sync and account
scope before interpreting it as an accuracy issue.
