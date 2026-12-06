//! X11 `GetImage` of the root window of the default screen. Wayland (no
//! `DISPLAY`) is `unsupported`; the portal is never tried.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt, ImageFormat, ImageOrder};
use x11rb::rust_connection::RustConnection;

use super::{Bgra, Focus, GrabError};
use crate::capture::policy::{FocusSnapshot, TitleRead, X11TitleEncoding};
use crate::presence::platform::linux::{Session, choose};

fn connect() -> Result<(RustConnection, usize), GrabError> {
    let display = std::env::var_os("DISPLAY");
    let wayland = std::env::var_os("WAYLAND_DISPLAY");
    match choose(display.as_deref(), wayland.as_deref()) {
        Session::X11 => RustConnection::connect(None).map_err(|_| GrabError::Error),
        Session::NoX11 => Err(GrabError::Unsupported),
    }
}

/// The focused window: `_NET_ACTIVE_WINDOW`, or the X input focus when
/// there is no window manager.
fn focused_window(conn: &RustConnection, root: u32) -> Option<u32> {
    let atom = xproto::intern_atom(conn, true, b"_NET_ACTIVE_WINDOW")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let window = if atom == 0 {
        None
    } else {
        xproto::get_property(conn, false, root, atom, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?
            .value32()
            .and_then(|mut v| v.next())
            .filter(|w| *w != 0)
    };
    match window {
        Some(window) => Some(window),
        None => Some(conn.get_input_focus().ok()?.reply().ok()?.focus),
    }
}

pub fn focus() -> Option<Focus> {
    let (conn, screen) = connect().ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let window = focused_window(&conn, root)?;
    Some(Focus {
        token: format!("x11:{window:x}"),
        display: screen.to_string(),
    })
}

/// The longest title read, in bytes. A longer title is cut short by the
/// server (`bytes_after > 0`) and so is unreadable: the policy never sees a
/// prefix that might hide a `.env` or `(Incognito)` past the cut.
const MAX_TITLE: u32 = 1024;

fn window_title(conn: &RustConnection, window: u32) -> TitleRead {
    let read = || -> Option<TitleRead> {
        let net_wm_name = xproto::intern_atom(conn, false, b"_NET_WM_NAME")
            .ok()?
            .reply()
            .ok()?
            .atom;
        let utf8 = xproto::intern_atom(conn, false, b"UTF8_STRING")
            .ok()?
            .reply()
            .ok()?
            .atom;
        let modern = xproto::get_property(conn, false, window, net_wm_name, utf8, 0, MAX_TITLE / 4)
            .ok()?
            .reply()
            .ok()?;
        // Present at all (even cut short or of another type): it is the title,
        // and a bad one fails closed rather than falling back to `WM_NAME`.
        if modern.type_ != u32::from(AtomEnum::NONE) {
            return Some(TitleRead::from_x11_property(
                &modern.value,
                modern.bytes_after,
                X11TitleEncoding::Utf8,
            ));
        }
        let legacy = xproto::get_property(
            conn,
            false,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            0,
            MAX_TITLE / 4,
        )
        .ok()?
        .reply()
        .ok()?;
        Some(TitleRead::from_x11_property(
            &legacy.value,
            legacy.bytes_after,
            X11TitleEncoding::Latin1,
        ))
    };
    read().unwrap_or(TitleRead::Unreadable)
}

/// The focused window's identity, category and title, read in one pass so
/// the opaque token names the very window that was checked.
pub fn snapshot() -> Option<FocusSnapshot> {
    let (conn, screen) = connect().ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let window = focused_window(&conn, root)?;
    let focus = Focus {
        token: format!("x11:{window:x}"),
        display: screen.to_string(),
    };
    // "instance\0class\0", matched by the category tables and dropped.
    let class = xproto::get_property(
        &conn,
        false,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        0,
        256,
    )
    .ok()
    .and_then(|cookie| cookie.reply().ok());
    let (instance, class) = match &class {
        Some(reply) => {
            let mut parts = reply.value.split(|b| *b == 0);
            (
                String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned(),
                String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned(),
            )
        }
        None => (String::new(), String::new()),
    };
    let title = window_title(&conn, window);
    Some(FocusSnapshot::x11(&instance, &class, focus, title))
}

pub fn grab(display: &str) -> Result<Bgra, GrabError> {
    let (conn, default_screen) = connect()?;
    let screen_index = display.parse::<usize>().map_err(|_| GrabError::Error)?;
    if screen_index != default_screen {
        return Err(GrabError::Error);
    }
    let setup = conn.setup();
    let screen = setup.roots.get(screen_index).ok_or(GrabError::Error)?;
    let (width, height) = (screen.width_in_pixels, screen.height_in_pixels);
    let bpp = setup
        .pixmap_formats
        .iter()
        .find(|f| f.depth == screen.root_depth)
        .map(|f| f.bits_per_pixel);
    // Only the 24/32-bit little-endian TrueColor layout (BGRX) is read.
    if bpp != Some(32) || setup.image_byte_order != ImageOrder::LSB_FIRST {
        return Err(GrabError::Unsupported);
    }
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, width, height, !0)
        .map_err(|_| GrabError::Error)?
        .reply()
        .map_err(|_| GrabError::Error)?;
    let expected = usize::from(width) * usize::from(height) * 4;
    if reply.data.len() != expected {
        return Err(GrabError::Error);
    }
    Ok(Bgra {
        width: u32::from(width),
        height: u32::from(height),
        pixels: reply.data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real `GetImage` under Xvfb (CI runs the suite under `xvfb-run`).
    #[test]
    fn the_real_x11_grab_reads_the_whole_screen() {
        if std::env::var_os("DISPLAY").is_none() {
            assert!(std::env::var_os("CI").is_none(), "CI runs under Xvfb");
            eprintln!("SKIPPED (no X display)");
            return;
        }
        let focus = focus().expect("an X display has a focus");
        let image = grab(&focus.display).unwrap_or_else(|e| {
            panic!("the real X11 grab failed ({e:?}); {}", why(&focus.display))
        });
        assert!(image.width > 0 && image.height > 0);
        assert_eq!(
            image.pixels.len(),
            image.width as usize * image.height as usize * 4
        );
        assert!(
            matches!(grab("7"), Err(GrabError::Error)),
            "an unknown screen"
        );
    }

    /// The same steps as [`grab`], each with its own error, for a failure
    /// message: [`GrabError`] carries no detail by design.
    fn why(display: &str) -> String {
        let (conn, default_screen) = match RustConnection::connect(None) {
            Ok(connected) => connected,
            Err(e) => return format!("a second connect fails: {e}"),
        };
        let setup = conn.setup();
        let Some(screen) = setup.roots.get(default_screen) else {
            return format!("no screen {default_screen}");
        };
        let bpp = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == screen.root_depth)
            .map(|f| f.bits_per_pixel);
        let shape = format!(
            "display {display:?}, default screen {default_screen}, {}x{} depth {} bpp {bpp:?}, \
             byte order {:?}",
            screen.width_in_pixels,
            screen.height_in_pixels,
            screen.root_depth,
            setup.image_byte_order
        );
        let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
        let again = match conn.get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, w, h, !0) {
            Err(e) => format!("sending GetImage fails: {e}"),
            Ok(cookie) => match cookie.reply() {
                Err(e) => format!("GetImage fails: {e:?}"),
                Ok(reply) => format!(
                    "a second GetImage returns {} bytes (expected {})",
                    reply.data.len(),
                    usize::from(w) * usize::from(h) * 4
                ),
            },
        };
        format!("{shape}; {again}")
    }
}
