//! The terminal client for the Open Traction Ingestion Spec.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;

use crate::bus::{EVENT_PATH, MAX_BODY_BYTES, parse_event};
use crate::config::DaemonConfig;
use crate::pause_client::{LocalRequest, UNREACHABLE_EXIT, send};
use crate::token::{BusToken, TOKEN_FILE};

const MAX_TOKEN_FILE_BYTES: u64 = 128;

#[cfg(unix)]
const USAGE: &str =
    "usage: traction ingest [--data-dir <path>] [--port <n>] [--socket-path <path>] < event.json";
#[cfg(not(unix))]
const USAGE: &str = "usage: traction ingest [--data-dir <path>] [--port <n>] < event.json";

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<DaemonConfig, &'static str> {
    let (mut data_dir, mut port) = (None, None);
    #[cfg(unix)]
    let mut socket_path = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some("--port") => {
                port = Some(
                    args.next()
                        .and_then(|v| v.to_str()?.parse::<u16>().ok())
                        .filter(|&port| port != 0)
                        .ok_or(USAGE)?,
                );
            }
            #[cfg(unix)]
            Some("--socket-path") => socket_path = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            _ => return Err(USAGE),
        }
    }
    let mut config = match data_dir {
        Some(dir) => DaemonConfig::new(dir),
        None => DaemonConfig::default_for_user().map_err(|_| "data_dir_unavailable")?,
    };
    if let Some(port) = port {
        config.http_port = port;
    }
    #[cfg(unix)]
    if let Some(path) = socket_path {
        config.socket_path = path;
    }
    Ok(config)
}

/// Reads one JSON event from stdin and submits it to the authenticated bus.
pub fn run(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let config = parse(args)?;
    let mut body = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_BODY_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| "unreadable_body")?;
    if body.len() > MAX_BODY_BYTES {
        return Err("body_too_large".into());
    }
    parse_event(&body)?;
    let body = std::str::from_utf8(&body).map_err(|_| "malformed_event")?;

    let mut token_bytes = zeroize::Zeroizing::new(Vec::new());
    File::open(config.data_dir.join(TOKEN_FILE))
        .and_then(|file| {
            file.take(MAX_TOKEN_FILE_BYTES + 1)
                .read_to_end(&mut token_bytes)
        })
        .map_err(|_| "token_unavailable")?;
    if token_bytes.len() as u64 > MAX_TOKEN_FILE_BYTES {
        return Err("token_unavailable".into());
    }
    let token = BusToken::parse(&token_bytes).ok_or("token_unavailable")?;
    let token = std::str::from_utf8(token.reveal()).expect("bus token is ASCII hex");
    let request = LocalRequest::new(config, "POST", EVENT_PATH, body);
    let reply = match send(&request, token) {
        Ok(reply) => reply,
        Err(_) => {
            eprintln!("traction: daemon_unreachable");
            return Err(format!("exit:{UNREACHABLE_EXIT}"));
        }
    };
    // Local validation reports validation reasons. Only emit fixed codes for
    // transport refusals, even if another process answered on the bus port.
    let reason = match reply.status {
        202 if reply.body == br#"{"status":"accepted"}"# => {
            println!("accepted");
            return Ok(());
        }
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        405 => "method_not_allowed",
        413 => "body_too_large",
        503 => "busy",
        _ => "unexpected_daemon_response",
    };
    Err(reason.into())
}
