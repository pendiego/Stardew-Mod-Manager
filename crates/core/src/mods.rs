//! Installed mods, scanned like SMAPI's `ModScanner`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::{Result, manifest::Dependency};

/// App-private folder inside `Mods`; SMAPI ignores dot folders.
pub const PRIVATE_DIR: &str = ".stardew-mod-hub";

#[derive(Debug, Clone)]
pub struct InstalledMod {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    /// Relative to `Mods`.
    pub folder: PathBuf,
    pub enabled: bool,
    pub content_pack: bool,
    /// Includes `content_pack_for`.
    pub dependencies: Vec<Dependency>,
    pub update_keys: Vec<String>,
    /// `no_manifest`, `xnb_mod` or `empty` for invalid folders.
    pub problem: Option<&'static str>,
    /// Ships with SMAPI; hidden by the UI.
    pub bundled: bool,
}

#[derive(Debug, Clone)]
pub struct Backup {
    pub id: String,
    pub folder: PathBuf,
    pub version: String,
    pub size: u64,
}

pub fn scan(_mods_dir: &Path) -> Result<Vec<InstalledMod>> {
    todo!()
}

/// Required dependencies of enabled mods that no enabled mod satisfies, by dependent mod ID.
pub fn missing(_mods: &[InstalledMod]) -> HashMap<String, Vec<Dependency>> {
    todo!()
}

pub fn set_enabled(_mods_dir: &Path, _folder: &Path, _on: bool) -> Result<()> {
    todo!()
}

pub fn uninstall(_mods_dir: &Path, _id: &str) -> Result<()> {
    todo!()
}

/// Brings back the backup of `id`, made by `uninstall` or by an update.
pub fn restore(_mods_dir: &Path, _id: &str) -> Result<()> {
    todo!()
}

pub fn backups(_mods_dir: &Path) -> Vec<Backup> {
    todo!()
}

pub fn clear_backups(_mods_dir: &Path) -> Result<()> {
    todo!()
}
