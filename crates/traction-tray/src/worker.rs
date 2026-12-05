//! The bus worker: every request runs on its own thread, so the UI thread
//! never waits on the network. One command at a time, in order.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::client::{Client, Offline, PauseFor};
use crate::menu::Status;

/// How often the helper polls on its own.
pub const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// What the UI asks the worker to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Refresh,
    Pause(PauseFor),
    Resume,
}

/// Starts the worker; every answer goes to `on_status` straight from the
/// reply of that request (Pause and Resume replies carry the new state, so
/// no extra poll follows them). Dropping the returned sender stops it.
pub fn spawn(
    client: Arc<Client>,
    on_status: impl FnMut(Result<Status, Offline>) + Send + 'static,
) -> Sender<Command> {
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
        })
        .expect("spawn the bus worker thread");
    tx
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
    use std::sync::mpsc;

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
