//! X11 `GetImage` of the root window of the default screen. Wayland (no
//! `DISPLAY`) is `unsupported`; the portal is never tried.

use std::fmt;
use std::num::ParseIntError;

use x11rb::connection::Connection;
use x11rb::errors::{ConnectError, ConnectionError, ReplyError};
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt, ImageFormat, ImageOrder};
use x11rb::rust_connection::RustConnection;

use super::{Bgra, Focus, GrabError};
use crate::capture::policy::{FocusSnapshot, TitleRead, X11TitleEncoding};
use crate::presence::platform::linux::{Session, choose};

enum X11GrabError {
    NoX11,
    Connect(ConnectError),
    InvalidScreenIndex(ParseIntError),
    NonDefaultScreen {
        requested: usize,
        default: usize,
    },
    MissingScreen {
        index: usize,
        available: usize,
    },
    UnsupportedPixelFormat {
        depth: u8,
        bits_per_pixel: Option<u8>,
        byte_order: ImageOrder,
    },
    GetImageRequest(ConnectionError),
    GetImageReply(ReplyError),
    UnexpectedImageLength {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for X11GrabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoX11 => f.write_str("no X11 session"),
            Self::Connect(error) => write!(f, "X11 connection failed: {error:?}"),
            Self::InvalidScreenIndex(error) => write!(f, "invalid X11 screen index: {error}"),
            Self::NonDefaultScreen { requested, default } => {
                write!(f, "requested X11 screen {requested}, default is {default}")
            }
            Self::MissingScreen { index, available } => {
                write!(f, "X11 setup has {available} screens and no screen {index}")
            }
            Self::UnsupportedPixelFormat {
                depth,
                bits_per_pixel,
                byte_order,
            } => write!(
                f,
                "unsupported X11 pixel format (depth {depth}, bpp {bits_per_pixel:?}, byte order {byte_order:?})"
            ),
            Self::GetImageRequest(error) => write!(f, "sending GetImage failed: {error:?}"),
            Self::GetImageReply(error) => write!(f, "GetImage reply failed: {error:?}"),
            Self::UnexpectedImageLength { expected, actual } => {
                write!(f, "GetImage returned {actual} bytes, expected {expected}")
            }
        }
    }
}

fn connect() -> Result<(RustConnection, usize), X11GrabError> {
    let display = std::env::var_os("DISPLAY");
    let wayland = std::env::var_os("WAYLAND_DISPLAY");
    match choose(display.as_deref(), wayland.as_deref()) {
        Session::X11 => RustConnection::connect(None).map_err(X11GrabError::Connect),
        Session::NoX11 => Err(X11GrabError::NoX11),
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
    grab_with_details(display).map_err(|error| match error {
        X11GrabError::NoX11 | X11GrabError::UnsupportedPixelFormat { .. } => GrabError::Unsupported,
        _ => GrabError::Error,
    })
}

fn grab_with_details(display: &str) -> Result<Bgra, X11GrabError> {
    let (conn, default_screen) = connect()?;
    let screen_index = display
        .parse::<usize>()
        .map_err(X11GrabError::InvalidScreenIndex)?;
    if screen_index != default_screen {
        return Err(X11GrabError::NonDefaultScreen {
            requested: screen_index,
            default: default_screen,
        });
    }
    let setup = conn.setup();
    let screen = setup
        .roots
        .get(screen_index)
        .ok_or(X11GrabError::MissingScreen {
            index: screen_index,
            available: setup.roots.len(),
        })?;
    let (width, height) = (screen.width_in_pixels, screen.height_in_pixels);
    let bpp = setup
        .pixmap_formats
        .iter()
        .find(|f| f.depth == screen.root_depth)
        .map(|f| f.bits_per_pixel);
    let visual = screen
        .allowed_depths
        .iter()
        .find(|d| d.depth == screen.root_depth)
        .and_then(|d| d.visuals.iter().find(|v| v.visual_id == screen.root_visual));
    if !is_bgrx(screen.root_depth, bpp, setup.image_byte_order, visual) {
        return Err(X11GrabError::UnsupportedPixelFormat {
            depth: screen.root_depth,
            bits_per_pixel: bpp,
            byte_order: setup.image_byte_order,
        });
    }
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, width, height, !0)
        .map_err(X11GrabError::GetImageRequest)?
        .reply()
        .map_err(X11GrabError::GetImageReply)?;
    let expected = usize::from(width) * usize::from(height) * 4;
    let actual = reply.data.len();
    if actual != expected {
        return Err(X11GrabError::UnexpectedImageLength { expected, actual });
    }
    Ok(Bgra {
        width: u32::from(width),
        height: u32::from(height),
        pixels: reply.data,
    })
}

/// The encoder reads byte-aligned B,G,R and ignores the fourth byte.
fn is_bgrx(
    depth: u8,
    bpp: Option<u8>,
    order: ImageOrder,
    visual: Option<&xproto::Visualtype>,
) -> bool {
    matches!(depth, 24 | 32)
        && bpp == Some(32)
        && order == ImageOrder::LSB_FIRST
        && visual.is_some_and(|v| {
            v.class == xproto::VisualClass::TRUE_COLOR
                && (v.red_mask, v.green_mask, v.blue_mask) == (0xff0000, 0xff00, 0xff)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_byte_aligned_truecolor_roots_decode_as_bgrx() {
        let mut root = xproto::Visualtype {
            class: xproto::VisualClass::TRUE_COLOR,
            red_mask: 0xff0000,
            green_mask: 0xff00,
            blue_mask: 0xff,
            ..Default::default()
        };
        let accepts = |depth, v: &_| is_bgrx(depth, Some(32), ImageOrder::LSB_FIRST, Some(v));
        assert!(accepts(24, &root));
        assert!(!accepts(30, &root));
        root.red_mask = 0x3ff00000;
        assert!(!accepts(32, &root));
        root.red_mask = 0xff0000;
        root.class = xproto::VisualClass::DIRECT_COLOR;
        assert!(!accepts(24, &root));
    }

    /// Real `GetImage` under Xvfb (CI runs the suite under `xvfb-run`).
    #[test]
    fn the_real_x11_grab_reads_the_whole_screen() {
        if std::env::var_os("DISPLAY").is_none() {
            assert!(std::env::var_os("CI").is_none(), "CI runs under Xvfb");
            eprintln!("SKIPPED (no X display)");
            return;
        }
        let focus = focus().expect("an X display has a focus");
        let image = grab_with_details(&focus.display).unwrap_or_else(|error| {
            panic!(
                "the real X11 grab failed for screen {:?}: {error}",
                focus.display
            )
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
}
