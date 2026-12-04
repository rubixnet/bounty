//! The OpenCode Adapter.
//!
//! - [`plugin`]: the posts of the Traction OpenCode plugin (V1 and V2),
//!   mapped to at most one content-free Traction Event each, plus Session
//!   Pause. The route path and the event-id helpers (shared with the
//!   `opencode.db` poller) live there.
//! - [`poller`]: the fallback source. A read-only reader of OpenCode's own
//!   `opencode.db` (V1 and V2 table sets, [`db`]) that runs only after a
//!   change notification and only while an OpenCode process is alive
//!   ([`liveness`]). Nothing is installed in OpenCode for it.

pub mod db;
pub mod liveness;
pub mod plugin;
pub mod poller;
#[cfg(target_os = "macos")]
mod vnode_watch;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The env var OpenCode reads to relocate its database.
pub const OPENCODE_DB_ENV: &str = "OPENCODE_DB";
/// The database's file name inside OpenCode's data folder.
pub const DB_FILE: &str = "opencode.db";

/// OpenCode's data folder: `<$XDG_DATA_HOME>/opencode` (absolute values
/// only), else `<home>/.local/share/opencode`, on every OS. `None` without
/// an absolute home.
fn data_dir(xdg_data_home: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    match xdg_data_home.map(Path::new) {
        Some(xdg) if xdg.is_absolute() => Some(xdg.join("opencode")),
        _ => home
            .filter(|home| home.is_absolute())
            .map(|home| home.join(".local").join("share").join("opencode")),
    }
}

/// The database the poller reads, from the values of `$OPENCODE_DB`,
/// `$XDG_DATA_HOME` and the home folder: `$OPENCODE_DB` (absolute, or
/// relative to OpenCode's data folder; `:memory:` has no file, so `None`),
/// else `<data folder>/opencode.db`. Channel databases
/// (`opencode-<channel>.db`) are not read.
pub fn resolve_db_path(
    opencode_db: Option<&OsStr>,
    xdg_data_home: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    match opencode_db {
        Some(value) if !value.is_empty() => {
            if value == ":memory:" {
                return None;
            }
            let path = Path::new(value);
            if path.is_absolute() {
                Some(path.to_path_buf())
            } else {
                data_dir(xdg_data_home, home).map(|dir| dir.join(path))
            }
        }
        _ => data_dir(xdg_data_home, home).map(|dir| dir.join(DB_FILE)),
    }
}

/// [`resolve_db_path`] for this process's environment.
pub fn db_path() -> Option<PathBuf> {
    resolve_db_path(
        std::env::var_os(OPENCODE_DB_ENV).as_deref(),
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::home_dir().as_deref(),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn resolve(db: Option<&str>, xdg: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
        resolve_db_path(db.map(OsStr::new), xdg.map(OsStr::new), home.map(Path::new))
    }

    #[test]
    fn the_default_is_under_xdg_data_home_else_the_home_folder() {
        assert_eq!(
            resolve(None, Some("/x/data"), Some("/h")),
            Some("/x/data/opencode/opencode.db".into())
        );
        assert_eq!(
            resolve(None, None, Some("/h")),
            Some("/h/.local/share/opencode/opencode.db".into())
        );
        for xdg in ["", "relative/dir"] {
            assert_eq!(
                resolve(None, Some(xdg), Some("/h")),
                Some("/h/.local/share/opencode/opencode.db".into()),
                "XDG_DATA_HOME={xdg:?}"
            );
        }
        assert_eq!(resolve(None, None, None), None);
        assert_eq!(resolve(None, None, Some("rel")), None);
    }

    #[test]
    fn opencode_db_is_absolute_or_relative_to_the_data_folder() {
        assert_eq!(
            resolve(Some("/tmp/oc.db"), Some("/x"), Some("/h")),
            Some("/tmp/oc.db".into())
        );
        assert_eq!(
            resolve(Some("custom.db"), Some("/x"), Some("/h")),
            Some("/x/opencode/custom.db".into())
        );
        assert_eq!(
            resolve(Some("sub/custom.db"), None, Some("/h")),
            Some("/h/.local/share/opencode/sub/custom.db".into())
        );
    }

    #[test]
    fn memory_turns_the_poller_off_and_an_empty_value_is_unset() {
        assert_eq!(resolve(Some(":memory:"), Some("/x"), Some("/h")), None);
        assert_eq!(
            resolve(Some(""), Some("/x"), Some("/h")),
            Some("/x/opencode/opencode.db".into())
        );
    }
}
