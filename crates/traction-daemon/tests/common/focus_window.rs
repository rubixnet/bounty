//! Real focused windows with a chosen app identity and title, for the
//! Gate 3 tests (Step 3b S2) on Linux (Xvfb) and Windows.
//!
//! - **Linux**: a real X11 window with the given `WM_CLASS` and title (or no
//!   title property at all), given the X input focus. There is no window
//!   manager under Xvfb, so the daemon's focus is the input focus.
//! - **Windows**: the app identity is the process's executable name, so the
//!   test binary copies itself to `<tmp>/<exe name>` (for example
//!   `1Password.exe`) and runs the copy; the copy's `focus_window_helper`
//!   test (below) opens a real foreground window with the given title and
//!   waits to be killed. Every test binary that uses this module declares
//!   `#[test] fn focus_window_helper() { common::focus_window::helper_main() }`.
//!
//! On macOS neither exists: the policy runs there against recorded focus
//! snapshots and an `#[ignore]`d real-focus test (spec deviation 3).
#![allow(dead_code, unused_imports)]

/// The identities the tests use. `(Linux WM_CLASS instance, class, Windows
/// executable name)`.
pub struct App {
    pub instance: &'static str,
    pub class: &'static str,
    pub exe: &'static str,
}

pub const PASSWORD_MANAGER: App = App {
    instance: "keepassxc",
    class: "KeePassXC",
    exe: "1Password.exe",
};
pub const BROWSER: App = App {
    instance: "Navigator",
    class: "firefox",
    exe: "firefox.exe",
};
pub const EDITOR: App = App {
    instance: "code",
    class: "Code",
    exe: "code.exe",
};
pub const TERMINAL: App = App {
    instance: "xterm",
    class: "XTerm",
    exe: "cmd.exe",
};
pub const OTHER: App = App {
    instance: "mystery",
    class: "Mystery",
    exe: "mystery-app.exe",
};

#[cfg(target_os = "linux")]
pub use linux::FocusedWindow;
#[cfg(windows)]
pub use windows::{FocusedWindow, helper_main};

#[cfg(target_os = "linux")]
mod linux {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ConnectionExt as _, CreateWindowAux, InputFocus, PropMode, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME};

    use super::App;

    /// A mapped, focused window. Closing the connection destroys it.
    pub struct FocusedWindow {
        _conn: RustConnection,
    }

    impl FocusedWindow {
        /// `title: None` leaves the window with no title property (its title
        /// cannot be read).
        pub fn open(app: &App, title: Option<&str>) -> Self {
            let (conn, screen_num) = RustConnection::connect(None).expect("an X display (Xvfb)");
            let screen = &conn.setup().roots[screen_num];
            let window = conn.generate_id().unwrap();
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                screen.root,
                10,
                10,
                320,
                200,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(screen.white_pixel),
            )
            .unwrap();
            let class = format!("{}\0{}\0", app.instance, app.class);
            conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                class.as_bytes(),
            )
            .unwrap();
            if let Some(title) = title {
                let net_wm_name = conn
                    .intern_atom(false, b"_NET_WM_NAME")
                    .unwrap()
                    .reply()
                    .unwrap()
                    .atom;
                let utf8 = conn
                    .intern_atom(false, b"UTF8_STRING")
                    .unwrap()
                    .reply()
                    .unwrap()
                    .atom;
                conn.change_property8(
                    PropMode::REPLACE,
                    window,
                    net_wm_name,
                    utf8,
                    title.as_bytes(),
                )
                .unwrap();
            }
            conn.map_window(window).unwrap();
            conn.sync().unwrap();
            conn.set_input_focus(InputFocus::POINTER_ROOT, window, CURRENT_TIME)
                .unwrap();
            conn.sync().unwrap();
            Self { _conn: conn }
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BLACK_BRUSH, BeginPaint, EndPaint, FillRect, GetStockObject, InvalidateRect, PAINTSTRUCT,
        WHITE_BRUSH,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow,
        GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, MSG,
        PM_REMOVE, PeekMessageW, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SetForegroundWindow,
        TranslateMessage, WM_PAINT, WNDCLASSW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

    use super::App;

    const TITLE_ENV: &str = "TRACTION_FOCUS_WINDOW_TITLE";
    /// The empty-title case: the env var holds this marker.
    const NO_TITLE: &str = "<<none>>";

    pub struct FocusedWindow {
        child: Child,
        _dir: tempfile::TempDir,
    }

    impl FocusedWindow {
        pub fn open(app: &App, title: Option<&str>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let copy = dir.path().join(app.exe);
            std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
            let child = Command::new(&copy)
                .args([
                    "--exact",
                    "focus_window_helper",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(TITLE_ENV, title.unwrap_or(NO_TITLE))
                .spawn()
                .expect("run the copied test binary");
            // Wait until the helper's own window is the foreground window
            // with the requested title. The process check matters for
            // `title: None`: any other window with an empty title (the
            // taskbar, a helper that is closing) would match the title alone.
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                if foreground_pid() == Some(child.id())
                    && foreground_title().as_deref() == title.or(Some(""))
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "the helper window never took focus"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            Self { child, _dir: dir }
        }
    }

    impl Drop for FocusedWindow {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn foreground_pid() -> Option<u32> {
        // SAFETY: plain queries; a null window is none.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            (pid != 0).then_some(pid)
        }
    }

    fn foreground_title() -> Option<String> {
        // SAFETY: plain queries; a null window is none.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            // Sized to the whole title, so a long one compares in full.
            let len = GetWindowTextLengthW(hwnd).max(0) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            Some(String::from_utf16_lossy(&buf[..n.max(0) as usize]))
        }
    }

    /// The helper window's pattern seed (one window per helper process).
    static PATTERN: AtomicU64 = AtomicU64::new(0);

    /// The helper paints a new grid this often: shorter than the tests'
    /// 300 ms capture interval, so two scheduled captures never see the
    /// same grid.
    const REPAINT_EVERY: Duration = Duration::from_millis(250);

    /// FNV-1a: a stable 64-bit seed per title.
    fn seed(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// Whether cell `i` of the 9 × 8 grid is white (splitmix64 of the seed).
    fn white(seed: u64, i: u64) -> bool {
        let mut z = seed.wrapping_add(i.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) & 1 == 1
    }

    /// Paints a full-screen 9 × 8 black-and-white grid chosen by the title
    /// and the current [`REPAINT_EVERY`] phase, like a live app redrawing
    /// its own content. The capture child's dHash is a 9 × 8 grid of the
    /// screen, so two grids sit far past the 3-bit skip distance. A screen
    /// that never changed would stay a `duplicate` of the daemon's first
    /// Frame of it for good, and that first Frame can be stamped before the
    /// test sees the window take focus (it polls every 100 ms): the control
    /// would then wait in vain for a Frame stamped after that. A fresh grid
    /// in every phase keeps each focused helper capturable for as long as
    /// it holds focus.
    unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m != WM_PAINT {
            return unsafe { DefWindowProcW(h, m, w, l) };
        }
        // SAFETY: the standard BeginPaint/EndPaint pair on this window.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut client: RECT = std::mem::zeroed();
            GetClientRect(h, &mut client);
            let seed = PATTERN.load(Ordering::Relaxed);
            for row in 0..8i32 {
                for col in 0..9i32 {
                    let cell = RECT {
                        left: client.right * col / 9,
                        top: client.bottom * row / 8,
                        right: client.right * (col + 1) / 9,
                        bottom: client.bottom * (row + 1) / 8,
                    };
                    let brush = if white(seed, (row * 9 + col) as u64) {
                        WHITE_BRUSH
                    } else {
                        BLACK_BRUSH
                    };
                    FillRect(dc, &cell, GetStockObject(brush));
                }
            }
            EndPaint(h, &ps);
        }
        0
    }

    /// Runs inside the copied binary: a real topmost foreground window with
    /// the requested title, until killed. A no-op in the normal test run.
    pub fn helper_main() {
        let Ok(title) = std::env::var(TITLE_ENV) else {
            return;
        };
        let base = seed(&title);
        PATTERN.store(base, Ordering::Relaxed);
        let title = if title == NO_TITLE {
            String::new()
        } else {
            title
        };
        // SAFETY: a standard window class, window and message pump.
        unsafe {
            let class: Vec<u16> = "TractionFocusHelper\0".encode_utf16().collect();
            let name: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let instance = GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(proc_);
            wc.hInstance = instance;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                class.as_ptr(),
                name.as_ptr(),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            let start = Instant::now();
            let mut phase = 0u128;
            loop {
                let now_phase = start.elapsed().as_millis() / REPAINT_EVERY.as_millis();
                if now_phase != phase {
                    phase = now_phase;
                    PATTERN.store(seed(&format!("{base:x}/{phase}")), Ordering::Relaxed);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                SetForegroundWindow(hwnd);
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}
