//! The bus worker: every request runs on its own thread, so the UI thread
//! never waits on the network. One command at a time, in order.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::client::{Client, Offline, PauseFor};
use crate::menu::{Action, Status};

/// How often the helper polls on its own.
pub const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// What the UI asks the worker to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Refresh,
    Pause(PauseFor),
    Resume,
}

/// The one log line for a worker that could not start.
pub fn unavailable_line(error: &std::io::Error) -> String {
    format!("traction-tray: worker_unavailable: {error}")
}

/// The bus command for a chosen action, or `None` when it must do nothing
/// (a Pause or Resume while the daemon is offline; Quit is handled apart).
pub fn command_for(action: Action, status: Status) -> Option<Command> {
    if status == Status::Offline {
        return None;
    }
    match action {
        Action::Pause30m => Some(Command::Pause(PauseFor::Minutes30)),
        Action::Pause2h => Some(Command::Pause(PauseFor::Hours2)),
        Action::PauseUntilResume => Some(Command::Pause(PauseFor::UntilResume)),
        Action::Resume => Some(Command::Resume),
        Action::Quit => None,
    }
}

/// Starts the worker; every answer goes to `on_status` straight from the
/// reply of that request (Pause and Resume replies carry the new state, so
/// no extra poll follows them). Dropping the returned sender stops it.
pub fn spawn(
    client: Arc<Client>,
    on_status: impl FnMut(Result<Status, Offline>) + Send + 'static,
) -> std::io::Result<Sender<Command>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut on_status = on_status;
    std::thread::Builder::new()
        .name("traction-tray-bus".to_owned())
        .spawn(move || {
            let mut pending: Option<Command> = None;
            loop {
                let command = match pending.take() {
                    Some(command) => command,
                    None => match rx.recv() {
                        Ok(command) => command,
                        Err(_) => return,
                    },
                };
                // Coalesce a burst of refreshes (menu opens, ticks) into one.
                if command == Command::Refresh {
                    while let Ok(next) = rx.try_recv() {
                        if next != Command::Refresh {
                            pending = Some(next);
                            break;
                        }
                    }
                }
                let answer = match command {
                    Command::Refresh => client.status(),
                    Command::Pause(how_long) => client.pause(how_long),
                    Command::Resume => client.resume(),
                };
                on_status(answer);
            }
        })?;
    Ok(tx)
}

/// Sends [`Command::Refresh`] every `interval` until the worker is gone.
pub fn spawn_ticker(commands: Sender<Command>, interval: Duration) {
    let spawned = std::thread::Builder::new()
        .name("traction-tray-tick".to_owned())
        .spawn(move || {
            loop {
                std::thread::sleep(interval);
                if commands.send(Command::Refresh).is_err() {
                    return;
                }
            }
        });
    // No ticker means polling only on menu open; never fatal.
    drop(spawned);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu;
    use std::sync::mpsc;

    #[test]
    fn offline_maps_every_action_to_no_command() {
        for action in [
            Action::Pause30m,
            Action::Pause2h,
            Action::PauseUntilResume,
            Action::Resume,
            Action::Quit,
        ] {
            assert_eq!(command_for(action, Status::Offline), None, "{action:?}");
        }
        // The hotkey path: offline has no hotkey action at all.
        assert_eq!(
            menu::hotkey_action(Status::Offline).and_then(|a| command_for(a, Status::Offline)),
            None
        );
    }

    #[test]
    fn quit_is_never_a_bus_command() {
        let paused = Status::Paused { until_ms: None };
        assert_eq!(command_for(Action::Quit, Status::Tracking), None);
        assert_eq!(command_for(Action::Quit, paused), None);
    }

    #[test]
    fn tracking_and_paused_map_to_the_right_bus_commands() {
        let paused = Status::Paused { until_ms: Some(1) };
        for status in [Status::Tracking, paused] {
            assert_eq!(
                command_for(Action::Pause30m, status),
                Some(Command::Pause(PauseFor::Minutes30))
            );
            assert_eq!(
                command_for(Action::Pause2h, status),
                Some(Command::Pause(PauseFor::Hours2))
            );
            assert_eq!(
                command_for(Action::PauseUntilResume, status),
                Some(Command::Pause(PauseFor::UntilResume))
            );
            assert_eq!(command_for(Action::Resume, status), Some(Command::Resume));
        }
        // The hotkey toggles: Pause 30m while tracking, Resume while paused.
        let toggled = |s| menu::hotkey_action(s).and_then(|a| command_for(a, s));
        assert_eq!(
            toggled(Status::Tracking),
            Some(Command::Pause(PauseFor::Minutes30))
        );
        assert_eq!(toggled(paused), Some(Command::Resume));
    }

    #[test]
    fn a_missing_worker_logs_one_line_and_leaves_the_menu_offline() {
        let error = std::io::Error::other("no threads");
        assert_eq!(
            unavailable_line(&error),
            "traction-tray: worker_unavailable: no threads"
        );
        let m = menu::model(Status::Offline, None);
        assert_eq!(m.status_line(), "Daemon offline");
        for a in [
            Action::Pause30m,
            Action::Pause2h,
            Action::PauseUntilResume,
            Action::Resume,
        ] {
            assert!(!m.item(a).enabled, "{a:?}");
        }
        assert!(m.item(Action::Quit).enabled);
    }

    #[test]
    fn the_ticker_refreshes_on_its_interval_and_stops_with_the_worker() {
        let (tx, rx) = mpsc::channel();
        spawn_ticker(tx, Duration::from_millis(20));
        for _ in 0..3 {
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(2)).unwrap(),
                Command::Refresh
            );
        }
        drop(rx);
    }
}
