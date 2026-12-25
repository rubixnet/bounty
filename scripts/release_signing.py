"""Sign staged release binaries and verify the executables shipped to users."""

import base64
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import subprocess
import tempfile
import uuid


MAC_SECRETS = (
    "TRACTION_MACOS_CERT_P12_BASE64",
    "TRACTION_MACOS_CERT_PASSWORD",
    "TRACTION_MACOS_NOTARY_KEY_P8_BASE64",
    "TRACTION_MACOS_NOTARY_KEY_ID",
    "TRACTION_MACOS_NOTARY_ISSUER_ID",
)
WINDOWS_SECRETS = (
    "TRACTION_WINDOWS_TENANT_ID",
    "TRACTION_WINDOWS_CLIENT_ID",
    "TRACTION_WINDOWS_CLIENT_SECRET",
    "TRACTION_WINDOWS_SIGNING_ENDPOINT",
    "TRACTION_WINDOWS_SIGNING_ACCOUNT",
    "TRACTION_WINDOWS_CERTIFICATE_PROFILE",
)
ARTIFACT_SIGNING_PACKAGE = "Microsoft.ArtifactSigning.Client"
ARTIFACT_SIGNING_VERSION = "1.0.151"
DEVELOPER_ID = (
    "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists "
    "and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
)


class SigningError(RuntimeError):
    pass


def take_credentials(system):
    # Neither Cargo nor installed executables need signing credentials.
    values = {name: os.environ.pop(name, "") for name in (*MAC_SECRETS, *WINDOWS_SECRETS)}
    names = {"Darwin": MAC_SECRETS, "Windows": WINDOWS_SECRETS}.get(system, ())
    credentials = {name: values[name] for name in names if values[name]}
    if credentials and len(credentials) != len(names):
        missing = ", ".join(name for name in names if name not in credentials)
        raise SigningError(f"incomplete {system} signing configuration, missing {missing}")
    return credentials


def native_command(stage, args, *, env=None, timeout=120):
    # Tool diagnostics and subprocess exceptions can contain credentials.
    try:
        result = subprocess.run(
            args, env=env, stdin=subprocess.DEVNULL, capture_output=True,
            check=True, timeout=timeout,
        )
    except subprocess.CalledProcessError as error:
        raise SigningError(f"{stage} failed (exit {error.returncode})") from None
    except subprocess.TimeoutExpired:
        raise SigningError(f"{stage} timed out") from None
    except (OSError, ValueError):
        raise SigningError(f"{stage} could not start") from None
    return result.stdout.decode("utf-8", errors="replace")


def decode_secret(value, name):
    try:
        return base64.b64decode(value, validate=True)
    except ValueError:
        raise SigningError(f"{name} must contain single-line base64") from None


def gpg_path(path, tool="gpg"):
    # Git for Windows ships MSYS GnuPG. It treats a drive-letter path as
    # relative to the checkout. Native Windows GnuPG needs the original path.
    executable = shutil.which(tool) if os.name == "nt" else None
    if executable:
        cygpath = Path(executable).with_name("cygpath.exe")
        if cygpath.is_file():
            return native_command("convert GnuPG path", [cygpath, "-au", "--", path]).rstrip("\r\n")
    return str(path)


def verify_manifest(directory, fingerprint):
    if not re.fullmatch(r"[A-F0-9]{40}", fingerprint):
        raise SigningError("TRACTION_RELEASE_GPG_FINGERPRINT must be the uppercase primary key fingerprint")
    directory = directory.resolve()
    keyring = directory / "traction-release-key.gpg"
    with tempfile.TemporaryDirectory(prefix="tr-gpg-verify-") as home:
        keys = native_command("read release public key", [
            "gpg", "--homedir", gpg_path(home), "--batch", "--with-colons", "--show-keys", gpg_path(keyring),
        ])
        primary_fingerprints = []
        primary = False
        for line in keys.splitlines():
            fields = line.split(":")
            if fields[0] == "pub":
                primary = True
            elif primary and fields[0] == "fpr":
                primary_fingerprints.append(fields[9])
                primary = False
        if primary_fingerprints != [fingerprint]:
            raise SigningError("release public key does not match the pinned fingerprint")
        native_command("verify detached release signature", [
            "gpgv", "--homedir", gpg_path(home, "gpgv"), "--keyring", gpg_path(keyring, "gpgv"),
            gpg_path(directory / "SHA256SUMS.asc", "gpgv"), gpg_path(directory / "SHA256SUMS", "gpgv"),
        ])


def sign_manifest(directory, fingerprint, key):
    if not re.fullmatch(r"[A-F0-9]{40}", fingerprint):
        raise SigningError("TRACTION_RELEASE_GPG_FINGERPRINT must be the uppercase primary key fingerprint")
    directory = directory.resolve()
    with tempfile.TemporaryDirectory(prefix="tr-gpg-sign-") as home:
        secret = Path(home) / "signing-key.gpg"
        secret.write_bytes(decode_secret(key, "TRACTION_RELEASE_GPG_PRIVATE_KEY_BASE64"))
        gpg = ["gpg", "--homedir", gpg_path(home), "--batch"]
        try:
            native_command("import release signing key", [*gpg, "--import", gpg_path(secret)])
            native_command("sign release checksums", [
                *gpg, "--local-user", fingerprint, "--digest-algo", "SHA256",
                "--armor", "--detach-sign", "--output", gpg_path(directory / "SHA256SUMS.asc"),
                gpg_path(directory / "SHA256SUMS"),
            ])
            native_command("export release public key", [
                *gpg, "--output", gpg_path(directory / "traction-release-key.gpg"), "--export", fingerprint,
            ])
        finally:
            native_command("stop temporary release signing agent", [
                "gpgconf", "--homedir", gpg_path(home, "gpgconf"), "--kill", "gpg-agent",
            ])
    verify_manifest(directory, fingerprint)


def sign_macos(scratch, binaries, credentials):
    cert_b64, password = (credentials[name] for name in MAC_SECRETS[:2])
    cert = scratch / "developer-id.p12"
    cert.write_bytes(decode_secret(cert_b64, MAC_SECRETS[0]))
    keychain = scratch / "release.keychain-db"
    keychain_password = secrets.token_hex(24)
    previous = shlex.split(native_command(
        "read user keychain search list", ["security", "list-keychains", "-d", "user"],
    ))
    native_command("create temporary signing keychain", [
        "security", "create-keychain", "-p", keychain_password, keychain,
    ])
    try:
        native_command("set temporary keychain search list", [
            "security", "list-keychains", "-d", "user", "-s", keychain, *previous,
        ])
        native_command("unlock temporary signing keychain", [
            "security", "unlock-keychain", "-p", keychain_password, keychain,
        ])
        native_command("import Developer ID certificate", [
            "security", "import", cert, "-f", "pkcs12", "-P", password,
            "-T", "/usr/bin/codesign", "-k", keychain,
        ])
        native_command("allow codesign to use the temporary signing key", [
            "security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:",
            "-s", "-k", keychain_password, keychain,
        ])
        identities = native_command("find Developer ID identity", [
            "security", "find-identity", "-v", "-p", "codesigning", keychain,
        ])
        matches = re.findall(r'(?m)^\s*\d+\) ([0-9A-Fa-f]{40}) "Developer ID Application: ', identities)
        if len(matches) != 1:
            raise SigningError("expected exactly one valid Developer ID Application identity")
        for binary in binaries:
            native_command(f"Developer ID signing for {binary.name}", [
                "/usr/bin/codesign", "--force", "--options", "runtime", "--timestamp",
                "--keychain", keychain, "--sign", matches[0], binary,
            ])
    finally:
        try:
            native_command("restore user keychain search list", [
                "security", "list-keychains", "-d", "user", "-s", *previous,
            ])
        finally:
            native_command("delete temporary signing keychain", ["security", "delete-keychain", keychain])


def notarize_macos(upload, credentials):
    key_b64, key_id, issuer = (credentials[name] for name in MAC_SECRETS[2:])
    key = upload.parent / "notary-key.p8"
    key.write_bytes(decode_secret(key_b64, MAC_SECRETS[2]))
    response = native_command("Apple notarization submission", [
        "xcrun", "notarytool", "submit", upload, "--key", key, "--key-id", key_id,
        "--issuer", issuer, "--wait", "--timeout", "30m", "--output-format", "json",
    ], timeout=2100)
    try:
        response = json.loads(response)
        submission = str(uuid.UUID(response["id"]))
        status = response["status"]
    except (KeyError, TypeError, ValueError, AttributeError):
        raise SigningError("Apple notarization did not return a valid submission result") from None
    if status != "Accepted":
        raise SigningError(f"Apple notarization did not accept submission {submission}")
    return {"status": "Accepted", "submission_id": submission}


def verify_macos(binary):
    native_command(f"Developer ID and notarization verification for {binary.name}", [
        "/usr/bin/codesign", "--verify", "--strict", "--check-notarization",
        "--test-requirement", f"={DEVELOPER_ID} and notarized", binary,
    ])


def windows_signtool():
    program_files = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"))
    sdk = program_files / "Windows Kits" / "10" / "bin"
    versions = [
        (tuple(map(int, binary.parents[1].name.split("."))), binary)
        for binary in sdk.glob("*/x64/signtool.exe")
        if re.fullmatch(r"\d+\.\d+\.\d+\.\d+", binary.parents[1].name)
    ]
    if not versions or max(versions)[0] < (10, 0, 22621, 0):
        raise SigningError("Artifact Signing requires x64 SignTool from Windows SDK 10.0.22621 or later")
    return max(versions)[1]


def sign_windows(scratch, binaries, credentials):
    tenant, client, secret, endpoint, account, profile = (credentials[name] for name in WINDOWS_SECRETS)
    signtool = windows_signtool()
    native_command("install Microsoft Artifact Signing client", [
        "nuget.exe", "install", ARTIFACT_SIGNING_PACKAGE, "-Version", ARTIFACT_SIGNING_VERSION,
        "-Source", "https://api.nuget.org/v3/index.json", "-OutputDirectory", scratch,
        "-ExcludeVersion", "-NonInteractive",
    ])
    dlib = scratch / ARTIFACT_SIGNING_PACKAGE / "bin" / "x64" / "Azure.CodeSigning.Dlib.dll"
    metadata = scratch / "artifact-signing.json"
    metadata.write_text(json.dumps({
        "Endpoint": endpoint,
        "CodeSigningAccountName": account,
        "CertificateProfileName": profile,
        "ExcludeCredentials": [
            "ManagedIdentityCredential", "WorkloadIdentityCredential", "SharedTokenCacheCredential",
            "VisualStudioCredential", "VisualStudioCodeCredential", "AzureCliCredential",
            "AzurePowerShellCredential", "AzureDeveloperCliCredential", "InteractiveBrowserCredential",
        ],
    }), encoding="utf-8")
    env = os.environ | {
        "AZURE_TENANT_ID": tenant, "AZURE_CLIENT_ID": client, "AZURE_CLIENT_SECRET": secret,
    }
    env.pop("AZURE_TOKEN_CREDENTIALS", None)
    native_command("Authenticode signing", [
        signtool, "sign", "/fd", "SHA256", "/tr", "http://timestamp.acs.microsoft.com",
        "/td", "SHA256", "/dlib", dlib, "/dmdf", metadata, *binaries,
    ], env=env, timeout=300)
    return signtool


def verify_windows(signtool, binary):
    native_command(f"Authenticode verification for {binary.name}", [
        signtool, "verify", "/pa", "/all", "/tw", binary,
    ])
