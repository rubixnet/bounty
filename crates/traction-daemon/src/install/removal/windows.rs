use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::super::autostart::windows::{DAEMON_VALUE, RUN_KEY, TRAY_VALUE, registry};
use super::super::user_env::{ENVIRONMENT_KEY, TOKEN_VAR, broadcast_environment_change};
use super::{Fingerprint, Kind};

const VALUES: [(Kind, &str, &str); 3] = [
    (Kind::LoginValue, RUN_KEY, DAEMON_VALUE),
    (Kind::LoginValue, RUN_KEY, TRAY_VALUE),
    (Kind::TokenValue, ENVIRONMENT_KEY, TOKEN_VAR),
];

fn location(key: &str, name: &str) -> PathBuf {
    PathBuf::from(format!(r"HKCU\{key}\{name}"))
}

pub(super) fn candidates() -> [(Kind, PathBuf); 3] {
    VALUES.map(|(kind, key, name)| (kind, location(key, name)))
}

pub(super) fn registry_location(kind: Kind, path: &Path) -> Option<(&'static str, &'static str)> {
    VALUES.into_iter().find_map(|(candidate, key, name)| {
        (kind == candidate && path == location(key, name)).then_some((key, name))
    })
}

pub(super) fn fingerprint(kind: Kind, path: &Path) -> io::Result<Option<Fingerprint>> {
    let (key, name) = registry_location(kind, path)
        .ok_or_else(|| io::Error::other("unrecognized registry location"))?;
    match registry::get(key, name) {
        Ok(data) => Ok(data.map(|data| Fingerprint::new(path.to_owned(), Some(data.as_bytes())))),
        Err(e)
            if e.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_UNSUPPORTED_TYPE as i32) =>
        {
            Ok(Some(Fingerprint::new(path.to_owned(), None)))
        }
        Err(e) => Err(e),
    }
}

pub(super) fn remove_value(kind: Kind, path: &Path) -> io::Result<()> {
    let (key, name) = registry_location(kind, path)
        .ok_or_else(|| io::Error::other("unrecognized registry location"))?;
    registry::delete(key, name)?;
    if kind == Kind::TokenValue {
        broadcast_environment_change();
    }
    Ok(())
}

/// Windows can rename a running executable but can keep its image mapped
/// until exit. Move it out of the installed path before allowing a reinstall.
pub(super) fn remove_binary(fingerprint: &Fingerprint, path: &Path) -> io::Result<()> {
    // Rust's Windows remove_file can ignore the read-only attribute on
    // modern Windows. Keep a user-protected executable in place for retry.
    if path.symlink_metadata()?.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "installed executable is read-only",
        ));
    }
    let current = std::env::current_exe()?.canonicalize()?;
    if fingerprint.target != current {
        return fs::remove_file(path);
    }
    match fs::remove_file(path) {
        Ok(()) => return Ok(()),
        Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => {}
        Err(e) => return Err(e),
    }
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .ok_or_else(|| io::Error::other("cannot find Windows PowerShell"))?;
    let powershell = system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let hash = fingerprint
        .sha256
        .as_deref()
        .ok_or_else(|| io::Error::other("missing executable hash"))?;
    let nonce = super::release_upgrade::nonce().map_err(io::Error::other)?;
    let dir = path.with_file_name(format!(".traction-uninstall-{nonce}"));
    fs::create_dir(&dir)?;
    let retired = dir.join("retired.exe");
    if let Err(error) = fs::rename(path, &retired) {
        let _ = fs::remove_dir(&dir);
        return Err(error);
    }

    // Use only the private staging path, with the original executable hash.
    // The cleanup process never revisits the now-vacant installation path.
    const CLEANUP: &str = r#"
$ErrorActionPreference = 'Stop'
$p = $env:TRACTION_RETIRED_BINARY
$d = [IO.Path]::GetDirectoryName($p)
Wait-Process -Id ([int]$env:TRACTION_UNINSTALL_PID) -Timeout 30 -ErrorAction SilentlyContinue
$reparse = [IO.FileAttributes]::ReparsePoint
for ($attempt = 0; ; $attempt++) {
    if ([IO.File]::GetAttributes($d).HasFlag($reparse) -or
        [IO.File]::GetAttributes($p).HasFlag($reparse)) { throw 'Retired executable path was redirected' }
    try {
        $stream = [IO.File]::OpenRead($p)
        try {
            $sha256 = [Security.Cryptography.SHA256]::Create()
            try { $digest = $sha256.ComputeHash($stream) }
            finally { $sha256.Dispose() }
        } finally { $stream.Dispose() }
        $hash = [BitConverter]::ToString($digest).Replace('-', '')
        if ($hash -ne $env:TRACTION_RETIRED_HASH) {
            throw 'Retired executable hash changed'
        }
        [IO.File]::Delete($p)
        break
    } catch {
        $code = $_.Exception.GetBaseException().HResult -band 0xffff
        if ($attempt -ge 19 -or $code -notin (5, 32)) { throw }
        [Threading.Thread]::Sleep(100)
    }
}
[IO.Directory]::Delete($d)
"#;
    if let Err(error) = Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "& ([scriptblock]::Create($env:TRACTION_UNINSTALL_CLEANUP))",
        ])
        .env("TRACTION_UNINSTALL_CLEANUP", CLEANUP)
        .env("TRACTION_UNINSTALL_PID", std::process::id().to_string())
        .env("TRACTION_RETIRED_BINARY", &retired)
        .env("TRACTION_RETIRED_HASH", hash)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .spawn()
    {
        fs::rename(&retired, path).map_err(|restore| {
            io::Error::other(format!(
                "cannot start cleanup ({error}) or restore {} ({restore})",
                retired.display()
            ))
        })?;
        let _ = fs::remove_dir(&dir);
        return Err(error);
    }
    Ok(())
}
