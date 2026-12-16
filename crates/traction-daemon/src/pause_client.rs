//! `traction-daemon pause [30m|2h]`, `resume` and `pause-status`: the
//! Device Pause from a terminal, through the running daemon's bus.
//!
//! The client reads `<data dir>/daemon.token` and sends one request to the
//! bus: over the Unix socket where there is one (macOS/Linux), else (or when
//! the socket cannot be reached) over loopback HTTP on `127.0.0.1:<port>`.
//! It speaks a minimal HTTP/1.1 itself, with a bounded connect, read and
//! write time and a bounded response size, so a stopped or stuck daemon never
//! hangs it. It never sends a time: the daemon stamps pause and resume with
//! its own clock.
//!
//! Output is one human line on stdout. Exit codes: `0` done, `1` a refusal
//! or a bad invocation, [`UNREACHABLE_EXIT`] when no daemon answers.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::bus::{PAUSE_PATH, RESUME_PATH};
use crate::config::DaemonConfig;
use crate::token::TOKEN_FILE;

/// The exit code when no daemon answers on the socket or the port.
pub const UNREACHABLE_EXIT: u8 = 3;
/// Connect, each read and each write.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// The most response bytes read (the bus answers well under 1 KiB).
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;

#[cfg(unix)]
const USAGE: &str = "usage: traction-daemon pause [30m|2h] [--data-dir <path>] [--port <n>] [--socket-path <path>]\n       \
    traction-daemon resume [--data-dir <path>] [--port <n>] [--socket-path <path>]\n       \
    traction-daemon pause-status [--data-dir <path>] [--port <n>] [--socket-path <path>]";
#[cfg(not(unix))]
const USAGE: &str = "usage: traction-daemon pause [30m|2h] [--data-dir <path>] [--port <n>]\n       \
    traction-daemon resume [--data-dir <path>] [--port <n>]\n       \
    traction-daemon pause-status [--data-dir <path>] [--port <n>]";

/// Which subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseCommand {
    Pause,
    Resume,
    Status,
}

/// What a parsed invocation asks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LocalRequest<'a> {
    method: &'static str,
    path: &'static str,
    body: &'a str,
    data_dir: PathBuf,
    port: u16,
    #[cfg(unix)]
    socket_path: PathBuf,
}

impl<'a> LocalRequest<'a> {
    pub(crate) fn new(
        config: DaemonConfig,
        method: &'static str,
        path: &'static str,
        body: &'a str,
    ) -> Self {
        Self {
            method,
            path,
            body,
            data_dir: config.data_dir,
            port: config.http_port,
            #[cfg(unix)]
            socket_path: config.socket_path,
        }
    }
}

fn parse(
    command: PauseCommand,
    mut args: impl Iterator<Item = OsString>,
) -> Result<LocalRequest<'static>, String> {
    let (mut data_dir, mut port) = (None::<PathBuf>, None::<u16>);
    #[cfg(unix)]
    let mut socket_path = None::<PathBuf>;
    let mut duration = None::<&'static str>;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some("--port") => {
                port = Some(
                    args.next()
                        .and_then(|v| v.into_string().ok())
                        .and_then(|v| v.parse().ok())
                        .filter(|&port| port != 0)
                        .ok_or(USAGE)?,
                );
            }
            #[cfg(unix)]
            Some("--socket-path") => socket_path = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some("30m") if command == PauseCommand::Pause && duration.is_none() => {
                duration = Some(r#"{"for":"30m"}"#);
            }
            Some("2h") if command == PauseCommand::Pause && duration.is_none() => {
                duration = Some(r#"{"for":"2h"}"#);
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    let mut config = match data_dir {
        Some(dir) => DaemonConfig::new(dir),
        None => DaemonConfig::default_for_user().map_err(|e| e.to_string())?,
    };
    if let Some(port) = port {
        config.http_port = port;
    }
    #[cfg(unix)]
    if let Some(socket_path) = socket_path {
        config.socket_path = socket_path;
    }
    let (method, path, body) = match command {
        PauseCommand::Pause => ("POST", PAUSE_PATH, duration.unwrap_or(r#"{"for":null}"#)),
        PauseCommand::Resume => ("POST", RESUME_PATH, "{}"),
        PauseCommand::Status => ("GET", PAUSE_PATH, ""),
    };
    Ok(LocalRequest::new(config, method, path, body))
}

/// Runs one subcommand: prints one line, or returns the error (an
/// `exit:<n>` error carries a bare exit code, its message already printed).
pub fn run_pause(
    command: PauseCommand,
    args: impl Iterator<Item = OsString>,
) -> Result<(), String> {
    let invocation = parse(command, args)?;
    let token = read_token(&invocation.data_dir)?;
    let reply = match send(&invocation, &token) {
        Ok(reply) => reply,
        Err(Failure::Unreachable) => {
            eprintln!(
                "traction-daemon: the daemon is not running or not answering on 127.0.0.1:{}; start it first",
                invocation.port
            );
            return Err(format!("exit:{UNREACHABLE_EXIT}"));
        }
        Err(Failure::NotAnswering) => {
            eprintln!(
                "traction-daemon: the daemon is not answering; the request may have been applied, so check with `traction-daemon pause-status`"
            );
            return Err(format!("exit:{UNREACHABLE_EXIT}"));
        }
    };
    match reply.status {
        200 => {}
        401 => {
            return Err(format!(
                "the daemon rejected the token in {}; is this the right --data-dir?",
                invocation.data_dir.join(TOKEN_FILE).display()
            ));
        }
        503 => return Err("the daemon is busy; try again".to_owned()),
        status => return Err(format!("the daemon refused the request ({status})")),
    }
    let line =
        describe(&reply.body).ok_or_else(|| "the daemon's answer was not understood".to_owned())?;
    println!("{line}");
    Ok(())
}

fn read_token(data_dir: &Path) -> Result<String, String> {
    std::fs::read_to_string(data_dir.join(TOKEN_FILE))
        .map(|text| text.trim().to_owned())
        .ok()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            format!(
                "cannot read the daemon token at {}; is the daemon set up for this --data-dir?",
                data_dir.join(TOKEN_FILE).display()
            )
        })
}

/// The one human line for a Device Pause status body.
fn describe(body: &[u8]) -> Option<String> {
    let status: serde_json::Value = serde_json::from_slice(body).ok()?;
    if !status["paused"].as_bool()? {
        return Some("Tracking".to_owned());
    }
    Some(match status["until_ms"].as_i64() {
        Some(until_ms) => format!("Paused until {}", utc_minute(until_ms)),
        None => "Paused until Resume".to_owned(),
    })
}

/// `YYYY-MM-DD HH:MM UTC` for Unix milliseconds.
fn utc_minute(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    // Civil date from days since the epoch (Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        in_day / 3_600_000,
        in_day / 60_000 % 60
    )
}

/// No daemon could be reached or it did not answer in time.
pub(crate) enum Failure {
    Unreachable,
    /// The request was sent but no answer came in time: it may have been
    /// applied.
    NotAnswering,
}

pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

/// Socket first where there is one; loopback HTTP when it cannot connect.
pub(crate) fn send(invocation: &LocalRequest<'_>, token: &str) -> Result<Reply, Failure> {
    #[cfg(unix)]
    if let Ok(stream) = connect_unix(&invocation.socket_path) {
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .and_then(|()| stream.set_write_timeout(Some(IO_TIMEOUT)))
            .map_err(|_| Failure::Unreachable)?;
        return exchange(stream, invocation, token);
    }
    send_tcp(invocation, token, IO_TIMEOUT)
}

fn send_tcp(
    invocation: &LocalRequest<'_>,
    token: &str,
    timeout: Duration,
) -> Result<Reply, Failure> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, invocation.port));
    let stream = TcpStream::connect_timeout(&addr, timeout).map_err(|_| Failure::Unreachable)?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|_| Failure::Unreachable)?;
    exchange(stream, invocation, token)
}

/// Check the authenticated HTTP bus used by the Harnesses during setup.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) fn release_install_ready(config: &DaemonConfig) -> bool {
    let request = LocalRequest {
        method: "GET",
        path: PAUSE_PATH,
        body: "",
        data_dir: config.data_dir.clone(),
        port: config.http_port,
        #[cfg(unix)]
        socket_path: config.socket_path.clone(),
    };
    read_token(&config.data_dir).is_ok_and(|token| {
        send_tcp(&request, &token, Duration::from_millis(250))
            .is_ok_and(|reply| reply.status == 200 && describe(&reply.body).is_some())
    })
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) fn request_release_stop(config: &DaemonConfig, nonce: &str) -> bool {
    let request = LocalRequest {
        method: "POST",
        path: crate::bus::RELEASE_STOP_PATH,
        body: nonce,
        data_dir: config.data_dir.clone(),
        port: config.http_port,
        #[cfg(unix)]
        socket_path: config.socket_path.clone(),
    };
    read_token(&config.data_dir).is_ok_and(|token| {
        send_tcp(&request, &token, Duration::from_secs(1)).is_ok_and(|reply| reply.status == 202)
    })
}

#[cfg(unix)]
fn connect_unix(path: &std::path::Path) -> std::io::Result<std::os::unix::net::UnixStream> {
    use socket2::{Domain, SockAddr, Socket, Type};

    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    socket.connect_timeout(&SockAddr::unix(path)?, IO_TIMEOUT)?;
    // A full Unix listen queue can report WouldBlock without a connection
    // in progress. Confirm connection before deciding to use this socket.
    socket.peer_addr()?;
    let fd: std::os::fd::OwnedFd = socket.into();
    Ok(fd.into())
}

/// One HTTP/1.1 request on `stream`, read to the daemon's close.
fn exchange(
    mut stream: impl Read + Write,
    invocation: &LocalRequest<'_>,
    token: &str,
) -> Result<Reply, Failure> {
    let request = bus_request(
        invocation.method,
        invocation.path,
        invocation.port,
        token,
        invocation.body,
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|_| Failure::Unreachable)?;
    let mut raw = Vec::new();
    // A reset after the reply started is the daemon closing early; what was
    // read is judged below.
    if let Err(error) = stream.take(MAX_RESPONSE_BYTES).read_to_end(&mut raw)
        && matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        )
        && raw.is_empty()
    {
        return Err(Failure::NotAnswering);
    }
    parse_reply(&raw).ok_or(Failure::Unreachable)
}

pub(crate) fn bus_request(method: &str, path: &str, port: u16, token: &str, body: &str) -> String {
    format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        method,
        path,
        port,
        body.len(),
        body,
    )
}

pub(crate) fn parse_reply(raw: &[u8]) -> Option<Reply> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let status = head.split_whitespace().nth(1)?.parse().ok()?;
    Some(Reply {
        status,
        body: raw[split + 4..].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> impl Iterator<Item = OsString> {
        items
            .iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn pause_takes_one_closed_duration_or_none() {
        let dir = ["--data-dir", "/tmp/x"];
        let with = |extra: &[&str]| parse(PauseCommand::Pause, args(&[extra, &dir].concat()));
        assert_eq!(with(&["30m"]).unwrap().body, r#"{"for":"30m"}"#);
        assert_eq!(with(&["2h"]).unwrap().body, r#"{"for":"2h"}"#);
        assert_eq!(with(&[]).unwrap().body, r#"{"for":null}"#);
        for bad in [&["1h"][..], &["30m", "2h"], &["--bogus"], &["0"]] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        assert!(parse(PauseCommand::Resume, args(&["30m"])).is_err());
        assert!(parse(PauseCommand::Status, args(&["--port", "0"])).is_err());
    }

    #[test]
    fn the_status_line_names_the_end_or_resume() {
        assert_eq!(describe(br#"{"paused":false}"#).unwrap(), "Tracking");
        assert_eq!(
            describe(br#"{"paused":true,"from_ms":1,"until_ms":null}"#).unwrap(),
            "Paused until Resume"
        );
        // 2026-12-05 12:34:56 UTC.
        assert_eq!(
            describe(br#"{"paused":true,"from_ms":1,"until_ms":1796474096000}"#).unwrap(),
            "Paused until 2026-12-05 12:34 UTC"
        );
        assert_eq!(utc_minute(0), "1970-01-01 00:00 UTC");
        assert!(describe(b"nope").is_none());
    }
}
