//! Where the daemon is and the one `[tray]` setting: `[tray] hotkey` in
//! `<data dir>/config.toml`.

use std::path::{Path, PathBuf};

/// The production Local Ingestion Bus port (`docs/protocol.md` section 1).
pub const DEFAULT_PORT: u16 = 41937;
/// The optional config file in the data folder.
pub const CONFIG_FILE: &str = "config.toml";

/// Everything the helper needs to find the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub data_dir: PathBuf,
    pub port: u16,
    #[cfg(unix)]
    pub socket_path: PathBuf,
}

/// `[tray] hotkey = "..."` from config text; `None` when absent.
pub fn hotkey_from_config(text: &str) -> Option<String> {
    let mut in_tray = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(table) = line.strip_prefix('[') {
            in_tray = table.split(']').next().map(str::trim) == Some("tray");
            continue;
        }
        if !in_tray {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "hotkey" {
            continue;
        }
        let value = value.trim();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let inner = value[1..].split(quote).next()?.trim();
        return (!inner.is_empty()).then(|| inner.to_owned());
    }
    None
}

/// Parses `--data-dir`, `--port` and (Unix) `--socket-path`; defaults are
/// `~/.traction`, 41937 and the daemon's own default socket.
pub fn parse_args(
    args: impl Iterator<Item = String>,
    home: Option<&Path>,
    xdg_runtime_dir: Option<&Path>,
) -> Result<Settings, String> {
    const USAGE: &str =
        "usage: traction-tray [--data-dir <path>] [--port <n>] [--socket-path <path>]";
    let (mut data_dir, mut port) = (None::<PathBuf>, None::<u16>);
    #[cfg(unix)]
    let mut socket_path = None::<PathBuf>;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => data_dir = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--port" => {
                port = Some(
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .filter(|&p| p != 0)
                        .ok_or(USAGE)?,
                );
            }
            #[cfg(unix)]
            "--socket-path" => socket_path = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let data_dir = match data_dir {
        Some(dir) => dir,
        None => home
            .filter(|h| h.is_absolute())
            .map(|h| h.join(".traction"))
            .ok_or("cannot determine the home folder; pass --data-dir")?,
    };
    #[cfg(unix)]
    let socket_path = socket_path.unwrap_or_else(|| match xdg_runtime_dir {
        Some(dir) if dir.is_absolute() => dir.join("traction.sock"),
        _ => data_dir.join("daemon.sock"),
    });
    #[cfg(not(unix))]
    let _ = xdg_runtime_dir;
    Ok(Settings {
        data_dir,
        port: port.unwrap_or(DEFAULT_PORT),
        #[cfg(unix)]
        socket_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> impl Iterator<Item = String> {
        items
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn the_hotkey_comes_only_from_the_tray_table() {
        let text = "[other]\nhotkey = \"nope\"\n\n[tray]\n# comment\nhotkey = \"ctrl+shift+KeyK\"  # why\n\n[x]\nhotkey = \"later\"\n";
        assert_eq!(hotkey_from_config(text).as_deref(), Some("ctrl+shift+KeyK"));
        assert_eq!(hotkey_from_config("[tray]\n"), None);
        assert_eq!(hotkey_from_config("hotkey = \"top\"\n"), None);
        assert_eq!(hotkey_from_config("[tray]\nhotkey = ''\n"), None);
        assert_eq!(
            hotkey_from_config("[tray]\nhotkey='alt+KeyP'\n").as_deref(),
            Some("alt+KeyP")
        );
    }

    #[test]
    fn defaults_follow_the_daemon() {
        // An absolute home on this OS (`/home/u` is relative on Windows).
        let home = if cfg!(windows) {
            Path::new(r"C:\Users\u")
        } else {
            Path::new("/home/u")
        };
        let s = parse_args(args(&[]), Some(home), None).unwrap();
        assert_eq!(s.data_dir, home.join(".traction"));
        assert_eq!(s.port, DEFAULT_PORT);
        #[cfg(unix)]
        assert_eq!(s.socket_path, Path::new("/home/u/.traction/daemon.sock"));
        #[cfg(unix)]
        {
            let s = parse_args(
                args(&[]),
                Some(Path::new("/home/u")),
                Some(Path::new("/run/user/1")),
            )
            .unwrap();
            assert_eq!(s.socket_path, Path::new("/run/user/1/traction.sock"));
        }
    }

    #[test]
    fn overrides_and_bad_input() {
        let s = parse_args(args(&["--data-dir", "/d", "--port", "7"]), None, None).unwrap();
        assert_eq!((s.data_dir.as_path(), s.port), (Path::new("/d"), 7));
        #[cfg(unix)]
        assert_eq!(s.socket_path, Path::new("/d/daemon.sock"));
        #[cfg(unix)]
        assert_eq!(
            parse_args(
                args(&["--data-dir", "/d", "--socket-path", "/s"]),
                None,
                None
            )
            .unwrap()
            .socket_path,
            Path::new("/s")
        );
        assert!(parse_args(args(&["--port", "0", "--data-dir", "/d"]), None, None).is_err());
        assert!(parse_args(args(&["--bogus"]), Some(Path::new("/h")), None).is_err());
        assert!(
            parse_args(args(&[]), None, None).is_err(),
            "no home, no data dir"
        );
    }
}
