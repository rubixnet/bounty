//! The `TRACTION_TOKEN` step every installer shares: the block in each shell
//! profile and, on Windows, the per-user environment variable.

use std::path::{Path, PathBuf};

use super::profile::{self, ProfileError};

/// What the token step did.
#[derive(Debug, Default)]
pub struct TokenSetup {
    /// The profiles holding the `TRACTION_TOKEN` block.
    pub profiles: Vec<PathBuf>,
    /// Where the per-user `TRACTION_TOKEN` was set (Windows only).
    pub user_env: Option<String>,
    pub warnings: Vec<String>,
}

/// Adds the block reading `token_file` to each profile (a profile that cannot
/// be written is a warning, so the others still get theirs) and, on Windows,
/// sets `TRACTION_TOKEN` under `HKCU\<windows_env_key>` from the token in
/// `data_dir` (a failure is a warning: the profiles still cover new
/// terminals).
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn install(
    profiles: &[PathBuf],
    token_file: &Path,
    data_dir: &Path,
    #[cfg(windows)] windows_env_key: &str,
) -> TokenSetup {
    let mut setup = TokenSetup::default();
    for path in profiles {
        match profile::install(path, token_file) {
            Ok(_) => setup.profiles.push(path.clone()),
            Err(ProfileError::UnclosedBlock) => setup.warnings.push(format!(
                "{} has a `{}` line without its `{}` line; it was left untouched",
                path.display(),
                profile::BLOCK_START,
                profile::BLOCK_END
            )),
            Err(ProfileError::Io(error)) => setup
                .warnings
                .push(format!("cannot update {}: {error}", path.display())),
        }
    }
    #[cfg(windows)]
    match super::user_env::set_token(data_dir, windows_env_key) {
        Ok(()) => {
            setup.user_env = Some(format!(
                "HKCU\\{}\\{}",
                windows_env_key,
                super::user_env::TOKEN_VAR
            ))
        }
        Err(error) => setup.warnings.push(format!(
            "cannot set TRACTION_TOKEN under HKCU\\{windows_env_key}: {error}"
        )),
    }
    setup
}
