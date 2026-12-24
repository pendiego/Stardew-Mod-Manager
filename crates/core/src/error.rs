use std::{fmt, io};

/// `code` is a stable identifier translated by the UI; `detail` is shown under it.
///
/// Codes: `game_not_found`, `not_a_game_dir`, `game_too_old`, `smapi_missing`, `game_running`,
/// `network`, `http`, `bad_archive`, `unsafe_archive`, `unsupported_archive`, `no_manifest`,
/// `xnb_mod`, `checksum`, `folder_exists`, `nexus_unavailable`, `downloads_dir_missing`,
/// `steam_running`, `steam_game`, `steam_config`, `app_update`, `app_running`, `app_install`,
/// `app_remove`, `io`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub detail: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        // A running game keeps mod DLLs open: Windows answers "access denied" or
        // "sharing violation" (32) to renames of their folders.
        let locked = e.kind() == io::ErrorKind::PermissionDenied
            || (cfg!(windows) && e.raw_os_error() == Some(32));
        Self::new(if locked { "game_running" } else { "io" }, e.to_string())
    }
}
