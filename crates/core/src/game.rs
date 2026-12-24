use std::{
    path::{Path, PathBuf},
    process::Command,
};

use crate::{Error, Result};

pub const SMAPI_EXE: &str = "StardewModdingAPI.exe";

pub fn is_game_dir(dir: &Path) -> bool {
    dir.join("Stardew Valley.dll").is_file()
}

/// The Steam folder and the game folder it installed.
pub(crate) fn steam_dirs() -> Option<(PathBuf, PathBuf)> {
    let steam = steamlocate::SteamDir::locate().ok()?;
    let (app, library) = steam.find_app(413150).ok()??;
    Some((steam.path().to_owned(), library.resolve_app_dir(&app)))
}

/// Steam, then the usual GOG folders, then the Xbox app folder.
pub fn find() -> Option<PathBuf> {
    let gog = ["C:\\Program Files", "C:\\Program Files (x86)"].iter().flat_map(|root| {
        ["GOG Galaxy\\Games", "GalaxyClient\\Games", "GOG Games"]
            .iter()
            .map(move |sub| PathBuf::from(format!("{root}\\{sub}\\Stardew Valley")))
    });
    let xbox = ('C'..='H').map(|d| PathBuf::from(format!("{d}:\\Program Files\\ModifiableWindowsApps\\Stardew Valley")));
    steam_dirs().map(|(_, game)| game).into_iter().chain(gog).chain(xbox).find(|p| is_game_dir(p))
}

/// First three parts of the game version in `Stardew Valley.deps.json`.
pub fn game_version(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("Stardew Valley.deps.json")).ok()?;
    let json: serde_json::Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
    let full = json["libraries"].as_object()?.keys().find_map(|k| k.strip_prefix("Stardew Valley/"))?;
    Some(full.split('.').take(3).collect::<Vec<_>>().join("."))
}

pub fn launch(dir: &Path) -> Result<()> {
    if !dir.join(SMAPI_EXE).is_file() {
        return Err(Error::new("smapi_missing", dir.display().to_string()));
    }
    // `start` gives SMAPI its own console; spawned directly from a GUI process it would be blank.
    let mut command = Command::new("cmd");
    command.args(["/C", "start", "", SMAPI_EXE]).current_dir(dir);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    command.spawn()?;
    Ok(())
}
