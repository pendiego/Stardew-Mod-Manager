//! SMAPI detection, installation and update checks.

use std::path::Path;

use crate::{
    Result,
    index::{Index, Release, SmapiRelease},
    mods::InstalledMod,
};

#[derive(Debug, Clone)]
pub struct Update {
    pub id: String,
    pub name: String,
    pub installed: String,
    pub version: String,
    pub source: Source,
}

#[derive(Debug, Clone)]
pub enum Source {
    Github(Box<Release>),
    Nexus(u32),
    Url(String),
}

pub fn installed_version(_game_dir: &Path) -> Option<String> {
    todo!()
}

pub fn install(_game_dir: &Path, _release: &SmapiRelease, _progress: &dyn Fn(u64, u64)) -> Result<()> {
    todo!()
}

pub fn updates(
    _installed: &[InstalledMod],
    _index: &Index,
    _smapi_version: &str,
    _game_version: &str,
) -> Result<Vec<Update>> {
    todo!()
}
