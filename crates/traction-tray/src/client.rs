//! The bus client: `GET /v1/pause`, `POST /v1/pause`, `POST /v1/resume`.
//!
//! A minimal HTTP/1.1 client over the daemon's Unix socket (macOS/Linux) or
//! loopback HTTP, with a bounded connect, read and write time and a bounded
//! response size, so a stopped or stuck daemon never hangs the helper. It
//! reads `<data dir>/daemon.token` itself and never sends a time. Any failure
//! maps to [`Offline`]; nothing here retries.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::menu::Status;
use crate::settings::Settings;

/// The daemon's token file in the data folder.
const TOKEN_FILE: &str = "daemon.token";
/// The most response bytes read (the bus answers well under 1 KiB).
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;

/// Connect, each read and each write.
pub const IO_TIMEOUT: Duration = Duration::from_secs(3);

/// How long to pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseFor {
    Minutes30,
    Hours2,
    UntilResume,
}

/// The daemon could not be used; the code says why (logged once per
/// transition, never shown raw to the user).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offline(pub &'static str);

/// A bus client for one daemon. Counts every request it attempts, so tests
/// can prove there is no retry storm.
#[derive(Debug)]
pub struct Client {
    settings: Settings,
    attempts: AtomicUsize,
}

impl Client {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            attempts: AtomicUsize::new(0),
        }
    }

    /// Requests attempted so far (each is one connection try).
    pub fn attempts(&self) -> usize {
        self.attempts.load(Ordering::Relaxed)
    }

    /// `GET /v1/pause`.
    pub fn status(&self) -> Result<Status, Offline> {
        self.request("GET", "")
    }

    /// `POST /v1/pause`; the reply is the new state.
    pub fn pause(&self, how_long: PauseFor) -> Result<Status, Offline> {
        let body = match how_long {
            PauseFor::Minutes30 => r#"{"for":"30m"}"#,
            PauseFor::Hours2 => r#"{"for":"2h"}"#,
            PauseFor::UntilResume => r#"{"for":null}"#,
        };
        self.request("POST", body)
    }

    /// `POST /v1/resume`; the reply is the new state.
    pub fn resume(&self) -> Result<Status, Offline> {
        self.request_to("POST", "/v1/resume", "{}")
    }

    fn request(&self, method: &str, body: &str) -> Result<Status, Offline> {
        self.request_to(method, "/v1/pause", body)
    }

    fn request_to(&self, method: &str, path: &str, body: &str) -> Result<Status, Offline> {
        let token = std::fs::read_to_string(self.settings.data_dir.join(TOKEN_FILE))
            .map(|text| text.trim().to_owned())
            .ok()
            .filter(|token| !token.is_empty())
            .ok_or(Offline("token_unreadable"))?;
        self.attempts.fetch_add(1, Ordering::Relaxed);
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.settings.port,
            body.len()
        );
        let raw = self.exchange(request.as_bytes())?;
        let (status, body) = parse_reply(&raw).ok_or(Offline("bad_reply"))?;
        match status {
            200 => parse_status(body).ok_or(Offline("bad_reply")),
            401 => Err(Offline("rejected_401")),
            503 => Err(Offline("busy_503")),
            _ => Err(Offline("rejected")),
        }
    }

    /// Socket first where there is one; loopback HTTP when it cannot connect.
    fn exchange(&self, request: &[u8]) -> Result<Vec<u8>, Offline> {
        #[cfg(unix)]
        if let Ok(stream) = connect_unix(&self.settings.socket_path) {
            stream
                .set_read_timeout(Some(IO_TIMEOUT))
                .and_then(|()| stream.set_write_timeout(Some(IO_TIMEOUT)))
                .map_err(|_| Offline("unreachable"))?;
            return roundtrip(stream, request);
        }
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.settings.port));
        let stream =
            TcpStream::connect_timeout(&addr, IO_TIMEOUT).map_err(|_| Offline("unreachable"))?;
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .and_then(|()| stream.set_write_timeout(Some(IO_TIMEOUT)))
            .map_err(|_| Offline("unreachable"))?;
        roundtrip(stream, request)
    }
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

/// One request, read to the daemon's close. The whole exchange is bounded by
/// the stream's own read and write timeouts.
fn roundtrip(mut stream: impl Read + Write, request: &[u8]) -> Result<Vec<u8>, Offline> {
    stream
        .write_all(request)
        .map_err(|_| Offline("unreachable"))?;
    let mut raw = Vec::new();
    match stream.take(MAX_RESPONSE_BYTES).read_to_end(&mut raw) {
        Ok(_) => Ok(raw),
        // A reset after the reply started is the daemon closing early; what
        // was read is judged by the caller.
        Err(_) if !raw.is_empty() => Ok(raw),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(Offline("not_answering"))
        }
        Err(_) => Err(Offline("unreachable")),
    }
}

fn parse_reply(raw: &[u8]) -> Option<(u16, &[u8])> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let status = head.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, &raw[split + 4..]))
}

/// A Device Pause status body as a [`Status`].
pub fn parse_status(body: &[u8]) -> Option<Status> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    if !value["paused"].as_bool()? {
        return Some(Status::Tracking);
    }
    Some(Status::Paused {
        until_ms: value["until_ms"].as_i64(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bodies_map_to_statuses() {
        assert_eq!(parse_status(br#"{"paused":false}"#), Some(Status::Tracking));
        assert_eq!(
            parse_status(br#"{"paused":true,"from_ms":1,"until_ms":null}"#),
            Some(Status::Paused { until_ms: None })
        );
        assert_eq!(
            parse_status(br#"{"paused":true,"from_ms":1,"until_ms":99}"#),
            Some(Status::Paused { until_ms: Some(99) })
        );
        assert_eq!(
            parse_status(br#"{"paused":true,"from_ms":1}"#),
            Some(Status::Paused { until_ms: None })
        );
        for bad in [&b"nope"[..], b"{}", br#"{"paused":"yes"}"#, b""] {
            assert_eq!(parse_status(bad), None, "{bad:?}");
        }
    }
}
