# Traction release archives

The [Release workflow](../.github/workflows/release.yml) builds these targets on native GitHub-hosted runners, one at a time.

| Target | End-user archive |
| --- | --- |
| macOS Apple Silicon | `traction-vVERSION-aarch64-apple-darwin.tar.gz` |
| macOS Intel | `traction-vVERSION-x86_64-apple-darwin.tar.gz` |
| Linux x64 | `traction-vVERSION-x86_64-unknown-linux-gnu.tar.gz` |
| Windows x64 | `traction-vVERSION-x86_64-pc-windows-msvc.zip` |

Each archive includes `traction`, the compatible `traction-daemon` executable, the separate `traction-tray` executable, and the AGPLv3 license. On Windows, executable names end in `.exe`. The `traction` and `traction-daemon` files contain the same executable. On Linux, the Tray Helper uses GTK 3 and Ayatana AppIndicator libraries. See the deployment guide for the separate `traction-server-vVERSION-<target>` archives. [Server deployment](deploy.md)

## Verify before unpacking

Download your archive, `SHA256SUMS` and `release.json` from the same Traction GitHub Release. Use that release as your trusted channel for the checksum manifest. Check that `release.json` identifies the version and source commit you intend to use. The manifest lists SHA-256 hashes for every archive and for `release.json`, which records the version, tag, source commit, target architecture and authenticated CLI smoke result.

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

The owner-only receipt at `~/.traction/install-linux.json` records installed binaries, login entries, and managed configuration fragments. It stores fingerprints of the managed fragments and tracks whether each was created, pre-existing, or modified. The Claude settings backup is recorded by path without its contents or fingerprint. Re-running the same archive leaves the configured entries in place. A different archive that conflicts with an existing executable is refused.

The release workflow runs the same shell pipeline for a fresh Linux x64 user against the exact assembled artifacts. Its `linux-install-<revision>` artifact records elapsed time from invocation to authenticated HTTP health, the 15-second target, and download conditions. The test measures a cold client fetching from a loopback mirror. Public GitHub download latency depends on the user's network.

## Install on macOS

Run this in Terminal as your regular user. Replace both occurrences of `v0.1.0` with the same published tag to select another release.

```sh
curl -fsSL https://github.com/rubixnet/bounty/releases/download/v0.1.0/install-macos.sh | sh -s -- v0.1.0
```

The bootstrap selects Apple Silicon or Intel and verifies that archive against the tagged release's `SHA256SUMS` before extraction. On Apple Silicon it also selects the native archive from a Rosetta shell. It installs `traction`, `traction-daemon`, and `traction-tray` in `~/.local/bin` and registers the daemon and Tray Helper under `~/Library/LaunchAgents`. It waits for authenticated daemon health and starts the Tray Helper in a logged-in desktop session. From a session without a GUI it starts the daemon directly and leaves the Tray Helper registered for GUI login.

Reopen your terminal and restart detected Claude Code and OpenCode sessions to pick up the integrations. The daemon discovers Codex rollouts without changing Codex configuration. Run `~/.local/bin/traction pause-status` to check the daemon. Pairing is initiated with `~/.local/bin/traction login`. Passive tracking uses reduced telemetry on macOS and leaves Visual Proof Mode off on a fresh install. Traction requests Screen Recording access only when you explicitly enable Visual Proof Mode.

macOS can show a background-item notification when LaunchAgents are registered. Gatekeeper can display an approval or block when opening downloaded software, depending on quarantine, native signing and local policy. Releases with `platform_signing: not_performed` have passed checksum verification and may carry ad hoc signatures. The installer leaves macOS security settings and quarantine controls in place. [Login items and background tasks](https://support.apple.com/en-mn/guide/deployment/depdca572563/1/web/1.0) · [Gatekeeper alerts](https://support.apple.com/en-us/102445)

The owner-only receipt at `~/.traction/install-macos.json` records the binaries, LaunchAgents and managed Harness and shell fragments. Rerunning the same release preserves the existing device identity and reuses running LaunchAgents. Existing binaries with different contents cause installation to stop.

The release workflow runs the published shell pipeline twice in an isolated home on each native macOS architecture before publication. The `macos-install-<target>-<revision>` artifacts report elapsed time from invocation to authenticated HTTP health, the 15-second target, signing state and download conditions. These measurements use fresh client staging and a loopback mirror of the assembled assets on a warm runner disk. They exclude GitHub network latency and interactive Gatekeeper approval time. The same check can be run on a logged-in Mac with no Traction jobs loaded.

```sh
python3 scripts/test_macos_install.py /path/to/assembled-release /tmp/macos-install.json
```

## Release evidence

A manual workflow dispatch uploads the verified release set to Actions. Pushing a `vVERSION` tag matching the Cargo workspace version publishes the same verified files to GitHub Releases after every target passes. Each job verifies the end-user archive before extraction, runs both executable names from the archive, and drives Device Pause over authenticated loopback HTTP against its packaged daemon in an isolated temporary profile. The workflow verifies every archive again after gathering all four native results and before publication. The Actions summary and `release.json` retain each target's OS, OS version, architecture, packaged version and source commit.

`SHA256SUMS` covers the final archives and `release.json`. Its authenticity comes from the GitHub Release download. `release.json` records `platform_signing` for each target separately. With no credentials, macOS and Windows report `not_performed` and Linux reports `not_applicable`. The macOS linker may apply an ad hoc signature in the `not_performed` build. A signed macOS target reports `developer_id_notarized` with Apple's accepted submission ID, and a signed Windows target reports `authenticode_verified`. Each signed target records the native verification tool and all four verified executable names in `platform_verification`.

`daemon_build_provenance` reports the separate optional device build statement. `TRACTION_CI_SIGNING_SEED` enables the Ed25519 statement embedded in the daemon, and an empty seed reports `self_built`. The statement covers the version, source commit and target triple. [Device build provenance](deploy.md#7-build-provenance-soft)

## Enable native signing

Set the chosen platform's full secret set under **Settings → Secrets and variables → Actions → Repository secrets**. The release workflow passes each set only to its native runner. You can enable either platform independently. Leave every secret for a platform unset to use its checksum-only path. A partial set fails before building, and a signing, notarization or native verification failure blocks publication of the release set. [GitHub repository secret permissions and setup](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets)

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

1. Run **Release → Run workflow** from the trusted revision you intend to release. This uploads an Actions artifact for inspection. Use the Actions summary or verified `release.json` to confirm the expected state and all four executable checks per enabled target. For macOS, confirm `notarization.status` is `Accepted` on both architectures. Keep the run link and its `release.json` as revision-specific evidence.
2. Download and check `SHA256SUMS` before unpacking both the client and server archives. Repeat native verification on the unpacked files. On macOS, the following check requires online access to Apple's notarization service. Set the team ID to the 10-character ID of the expected publisher.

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

3. Once the dispatch passes, publish through the standard matching `vVERSION` tag. The tag run builds and verifies its own artifacts. Keep credential values in Actions secrets and trusted signing sessions. CI failures report the failed stage and exit code. For an Apple rejection with a submission ID, obtain the submission log using `xcrun notarytool log` with your notary credentials in a private session. For Windows, check the account region, profile role assignment and client secret expiry in Azure.

## Local release check

To reproduce the release check from source on a native target, use Python 3.12 or later and the pinned Rust toolchain. Install the applicable native build dependencies first. Give the build a new output directory outside the checkout.

```sh
python3 scripts/release.py build aarch64-apple-darwin /tmp/traction-target-release
```

Local evidence marks a dirty checkout explicitly. CI requires a clean checkout to report the exact corresponding revision.
