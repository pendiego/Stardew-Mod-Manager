//! The only code that replaces user files.

use std::path::Path;

use crate::{
    Result,
    index::{Index, Release},
    manifest::Dependency,
    mods::InstalledMod,
};

#[derive(Debug, Clone)]
pub struct NexusDep {
    pub id: String,
    pub name: String,
    pub nexus: u32,
}

#[derive(Debug, Clone, Default)]
pub struct InstallPlan {
    /// Dependencies first; one entry per download URL.
    pub github: Vec<Release>,
    pub nexus: Vec<NexusDep>,
    /// IDs installed but disabled.
    pub enable: Vec<String>,
    pub unknown: Vec<String>,
}

pub fn extract(_archive: &Path, _out: &Path) -> Result<()> {
    todo!()
}

/// Installs every mod in the archive; all or nothing. Returns the installed mods.
pub fn install_archive(_archive: &Path, _mods_dir: &Path) -> Result<Vec<InstalledMod>> {
    todo!()
}

/// Resolves `roots` and their required dependencies. `anyway` installs a root's GitHub release even
/// when it is not `installable`. To update a mod, pass it with `min_version` set to the new version.
pub fn plan(_roots: &[Dependency], _anyway: bool, _installed: &[InstalledMod], _index: &Index) -> InstallPlan {
    todo!()
}

/// Deletes leftovers of an interrupted install.
pub fn cleanup_tmp(_mods_dir: &Path) {
    todo!()
}
