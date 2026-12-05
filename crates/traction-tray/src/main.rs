//! `traction-tray`: the thin shell around the tested library. It owns the
//! native event loop, the tray icon and the OS hotkey; every decision (menu
//! contents, what the hotkey does, what to log) lives in the library.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use global_hotkey::GlobalHotKeyEvent;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

use traction_tray::client::{Client, Offline, PauseFor};
use traction_tray::hotkey;
use traction_tray::icon;
use traction_tray::lock::{LockError, TrayLock};
use traction_tray::menu::{self, Action, IconState, MenuModel, Status};
use traction_tray::settings::{self, CONFIG_FILE};
use traction_tray::time;
use traction_tray::worker::{self, Command, POLL_INTERVAL};

/// Opening the menu refreshes, but never more often than this.
const MIN_REFRESH_GAP: Duration = Duration::from_secs(1);

enum UserEvent {
    Status(Result<Status, Offline>),
    Menu(MenuEvent),
    Tray,
    Hotkey(GlobalHotKeyEvent),
}

fn main() -> ExitCode {
    let settings = match settings::parse_args(
        std::env::args().skip(1),
        std::env::home_dir().as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .as_deref(),
    ) {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("traction-tray: {message}");
            return ExitCode::from(2);
        }
    };
    let _lock = match TrayLock::acquire(&settings.data_dir) {
        Ok(lock) => lock,
        Err(LockError::AlreadyRunning) => {
            println!(
                "traction-tray: already running for {}; exiting",
                settings.data_dir.display()
            );
            return ExitCode::SUCCESS;
        }
        Err(LockError::Io(error)) => {
            eprintln!("traction-tray: cannot take the tray lock: {error}");
            return ExitCode::from(1);
        }
    };
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("traction-tray: no graphical session (DISPLAY/WAYLAND_DISPLAY unset); exiting");
        return ExitCode::from(1);
    }
    let hotkey_spec = std::fs::read_to_string(settings.data_dir.join(CONFIG_FILE))
        .ok()
        .and_then(|text| settings::hotkey_from_config(&text));
    run(settings, hotkey_spec);
}

fn run(settings: settings::Settings, hotkey_spec: Option<String>) -> ! {
    let mut builder = EventLoopBuilder::<UserEvent>::with_user_event();
    let mut event_loop = builder.build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        // A menu bar app: no Dock icon, no app menu.
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let _ = &mut event_loop;
    let proxy = event_loop.create_proxy();

    let client = Arc::new(Client::new(settings));
    let commands = {
        let proxy = proxy.clone();
        worker::spawn(client, move |answer| {
            let _ = proxy.send_event(UserEvent::Status(answer));
        })
    };
    worker::spawn_ticker(commands.clone(), POLL_INTERVAL);

    {
        let menu_proxy = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| {
            let _ = menu_proxy.send_event(UserEvent::Menu(event));
        })));
        let tray_proxy = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |_event| {
            let _ = tray_proxy.send_event(UserEvent::Tray);
        }));
        GlobalHotKeyEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(UserEvent::Hotkey(event));
        }));
    }

    let mut shell: Option<Shell> = None;
    let mut status = Status::Offline;
    let mut shown_icon: Option<IconState> = None;
    let mut last_refresh = Instant::now();
    let mut hotkey_state: Option<hotkey::Installed> = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                // The tray and the hotkey are created once the loop runs
                // (macOS needs the AppKit loop live).
                shell = Shell::new();
                let installed = hotkey::install(hotkey_spec.as_deref());
                if let Some(line) = hotkey::log_line(&installed.outcome) {
                    // Once, here; the helper carries on without a hotkey.
                    eprintln!("{line}");
                }
                hotkey_state = Some(installed);
                if let Some(shell) = &shell {
                    shell.apply(&menu::model(status, local_offset(status)));
                }
                let _ = commands.send(Command::Refresh);
            }
            Event::UserEvent(UserEvent::Status(answer)) => {
                let (new_status, reason) = match answer {
                    Ok(new_status) => (new_status, None),
                    Err(Offline(code)) => (Status::Offline, Some(code)),
                };
                if let Some(line) = menu::transition_line(shown_icon, new_status, reason) {
                    eprintln!("{line}");
                }
                status = new_status;
                let model = menu::model(status, local_offset(status));
                shown_icon = Some(model.icon);
                if let Some(shell) = &shell {
                    shell.apply(&model);
                }
            }
            Event::UserEvent(UserEvent::Menu(event)) => {
                if let Some(action) = shell.as_ref().and_then(|s| s.action(&event.id)) {
                    if action == Action::Quit {
                        shell = None;
                        *control_flow = ControlFlow::Exit;
                    } else if let Some(command) = command_for(action, status) {
                        let _ = commands.send(command);
                    }
                }
            }
            Event::UserEvent(UserEvent::Tray) => {
                // Hovering or clicking the icon is the closest signal to "the
                // menu is opening": refresh, rate-limited.
                if last_refresh.elapsed() >= MIN_REFRESH_GAP {
                    last_refresh = Instant::now();
                    let _ = commands.send(Command::Refresh);
                }
            }
            Event::UserEvent(UserEvent::Hotkey(event)) => {
                let id = hotkey_state.as_ref().and_then(|h| h.id);
                if hotkey::is_press(event.id(), event.state(), id)
                    && let Some(action) = menu::hotkey_action(status)
                    && let Some(command) = command_for(action, status)
                {
                    let _ = commands.send(command);
                }
            }
            Event::LoopDestroyed => {
                shell = None;
                hotkey_state = None;
            }
            _ => {}
        }
    })
}

/// The bus command for a chosen action, or `None` when it must do nothing
/// (a Pause or Resume while the daemon is offline; Quit is handled apart).
fn command_for(action: Action, status: Status) -> Option<Command> {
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

/// The OS local offset for the shown end time (`None`: UTC is labelled).
fn local_offset(status: Status) -> Option<i32> {
    match status {
        Status::Paused {
            until_ms: Some(ms), ..
        } => time::local_utc_offset_secs(ms),
        _ => None,
    }
}

/// The real tray icon and menu items.
struct Shell {
    tray: Option<TrayIcon>,
    status_line: MenuItem,
    items: Vec<(Action, MenuItem)>,
}

impl Shell {
    fn new() -> Option<Self> {
        let initial = menu::model(Status::Offline, None);
        let menu = Menu::new();
        let status_line = MenuItem::new(initial.status_line(), false, None);
        let mut items = Vec::new();
        let _ = menu.append(&status_line);
        let _ = menu.append(&PredefinedMenuItem::separator());
        for item in initial.items.iter().skip(1) {
            let Some(action) = item.action else { continue };
            if action == Action::Quit {
                let _ = menu.append(&PredefinedMenuItem::separator());
            }
            let entry = MenuItem::new(&item.label, item.enabled, None);
            let _ = menu.append(&entry);
            items.push((action, entry));
        }
        let icon = to_icon(initial.icon)?;
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Traction");
        // macOS: a monochrome template image the OS recolours for light/dark.
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon);
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon);
        let tray = builder.build();
        match tray {
            Ok(tray) => Some(Self {
                tray: Some(tray),
                status_line,
                items,
            }),
            Err(error) => {
                eprintln!("traction-tray: tray_unavailable: {error}");
                None
            }
        }
    }

    fn apply(&self, model: &MenuModel) {
        self.status_line.set_text(model.status_line());
        for (action, entry) in &self.items {
            let item = model.item(*action);
            entry.set_text(&item.label);
            entry.set_enabled(item.enabled);
        }
        if let Some(tray) = &self.tray {
            if let Some(icon) = to_icon(model.icon) {
                #[cfg(target_os = "macos")]
                let _ = tray.set_icon_templated(Some(icon));
                #[cfg(not(target_os = "macos"))]
                let _ = tray.set_icon(Some(icon));
            }
            let _ = tray.set_tooltip(Some(format!("Traction: {}", model.status_line())));
        }
    }

    fn action(&self, id: &MenuId) -> Option<Action> {
        self.items
            .iter()
            .find(|(_, entry)| entry.id() == id)
            .map(|(action, _)| *action)
    }
}

fn to_icon(state: IconState) -> Option<Icon> {
    Icon::from_rgba(
        icon::rgba(state, cfg!(target_os = "macos")),
        icon::SIZE,
        icon::SIZE,
    )
    .ok()
}
