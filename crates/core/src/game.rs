use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use crate::{Error, Result, version};

pub const SMAPI_EXE: &str = "StardewModdingAPI.exe";

/// The current SMAPI's `MinimumGameVersion`.
const OLDEST: &str = "1.6.14";

pub fn is_game_dir(dir: &Path) -> bool {
    dir.join("Stardew Valley.dll").is_file()
}

/// Whether `dir` holds a game that mods can be installed in.
pub fn check_dir(dir: &Path) -> Result<()> {
    let fail = |code| Err(Error::new(code, dir.display().to_string()));
    if !is_game_dir(dir) {
        // Up to 1.5.4 the game had no `Stardew Valley.dll`.
        return fail(if dir.join("Stardew Valley.exe").is_file() { "game_too_old" } else { "not_a_game_dir" });
    }
    if game_version(dir).is_some_and(|found| version::newer(OLDEST, &found)) {
        return fail("game_too_old");
    }
    Ok(())
}

pub fn same_dir(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

pub(crate) fn steam_dirs() -> Option<(PathBuf, PathBuf)> {
    let steam = steamlocate::SteamDir::locate().ok()?;
    let (app, library) = steam.find_app(413150).ok()??;
    Some((steam.path().to_owned(), library.resolve_app_dir(&app)))
}

/// Adds `dir` when it holds the game and no other spelling of it is in `found`.
fn add(found: &mut Vec<PathBuf>, dir: PathBuf) {
    if is_game_dir(&dir) && !found.iter().any(|other| same_dir(other, &dir)) {
        found.push(dir);
    }
}

/// Steam, the Windows uninstall entries, then the usual GOG and Xbox app folders.
pub fn known() -> Vec<PathBuf> {
    let gog = ["C:\\Program Files", "C:\\Program Files (x86)"].iter().flat_map(|root| {
        ["GOG Galaxy\\Games", "GalaxyClient\\Games", "GOG Games"]
            .iter()
            .map(move |sub| PathBuf::from(format!("{root}\\{sub}\\Stardew Valley")))
    });
    let xbox = ('C'..='H').map(|d| PathBuf::from(format!("{d}:\\Program Files\\ModifiableWindowsApps\\Stardew Valley")));
    let steam = steam_dirs().map(|(_, game)| game);
    let mut found = Vec::new();
    for dir in steam.into_iter().chain(uninstall_entries()).chain(gog).chain(xbox) {
        add(&mut found, dir);
    }
    found
}

#[cfg(windows)]
fn uninstall_entries() -> Vec<PathBuf> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    };

    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    const UNINSTALL_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut found = Vec::new();
    for (hive, path) in
        [(HKEY_LOCAL_MACHINE, UNINSTALL), (HKEY_CURRENT_USER, UNINSTALL), (HKEY_LOCAL_MACHINE, UNINSTALL_32)]
    {
        let Ok(list) = RegKey::predef(hive).open_subkey(path) else { continue };
        for app in list.enum_keys().flatten().filter_map(|name| list.open_subkey(name).ok()) {
            if !app.get_value::<String, _>("DisplayName").is_ok_and(|name| name.starts_with("Stardew Valley")) {
                continue;
            }
            let Ok(location) = app.get_value::<String, _>("InstallLocation") else { continue };
            let dir = PathBuf::from(location.trim_matches('"'));
            // An empty or relative value would be read against the current folder.
            if dir.is_absolute() {
                found.push(dir);
            }
        }
    }
    found
}

#[cfg(not(windows))]
fn uninstall_entries() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(windows)]
fn fixed_drives() -> Vec<PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_FIXED: u32 = 3;
    ('A'..='Z')
        .filter_map(|letter| {
            let root = [letter as u16, u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: `root` is NUL-terminated.
            (unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED).then(|| PathBuf::from(format!("{letter}:\\")))
        })
        .collect()
}

#[cfg(not(windows))]
fn fixed_drives() -> Vec<PathBuf> {
    Vec::new()
}

/// Looks for copies on the fixed drives and in the home folder, four folders deep, for at most `limit`.
pub fn sweep(limit: Duration) -> Vec<PathBuf> {
    let deadline = Instant::now() + limit;
    search(fixed_drives().into_iter().chain(std::env::home_dir()).collect(), 4, deadline)
}

/// System and tool folders that never hold a game, and are slow or private to walk.
fn skipped(name: &OsStr) -> bool {
    const SKIPPED: [&str; 8] = [
        "Windows",
        "Windows.old",
        "ProgramData",
        "$Recycle.Bin",
        "System Volume Information",
        "Recovery",
        "AppData",
        "node_modules",
    ];
    name.as_encoded_bytes().starts_with(b".") || SKIPPED.iter().any(|skip| name.eq_ignore_ascii_case(skip))
}

/// Breadth-first from `roots`, so what is found before the deadline is what sits closest to them.
fn search(roots: Vec<PathBuf>, depth: u32, deadline: Instant) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut queue: VecDeque<(PathBuf, u32)> = roots.into_iter().map(|root| (root, 0)).collect();
    while let Some((dir, level)) = queue.pop_front() {
        if Instant::now() >= deadline {
            break;
        }
        if is_game_dir(&dir) {
            add(&mut found, dir);
            continue;
        }
        if level == depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if Instant::now() >= deadline {
                break;
            }
            // `is_dir` is false for symlinks and junctions, so links are not followed.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) && !skipped(&entry.file_name()) {
                queue.push_back((entry.path(), level + 1));
            }
        }
    }
    found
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// Creates the game in `dir`, with a `deps.json` of `version` unless it is empty.
    fn game(dir: &Path, version: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("Stardew Valley.dll"), "").unwrap();
        if !version.is_empty() {
            let deps = format!(r#"{{"libraries":{{"Stardew Valley/{version}.24356":{{}}}}}}"#);
            fs::write(dir.join("Stardew Valley.deps.json"), deps).unwrap();
        }
    }

    fn code(dir: &Path) -> Option<&'static str> {
        check_dir(dir).err().map(|e| e.code)
    }

    fn walk(roots: &[&Path]) -> Vec<PathBuf> {
        let roots = roots.iter().map(|root| root.to_path_buf()).collect();
        let mut found = search(roots, 4, Instant::now() + Duration::from_secs(60));
        found.sort();
        found
    }

    #[test]
    fn check_dir_tells_old_copies_from_wrong_folders() {
        let root = tempdir().unwrap();
        let empty = root.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert_eq!(code(&empty), Some("not_a_game_dir"));

        let ancient = root.path().join("ancient");
        fs::create_dir(&ancient).unwrap();
        fs::write(ancient.join("Stardew Valley.exe"), "").unwrap();
        assert_eq!(code(&ancient), Some("game_too_old"));

        for (version, expected) in [
            ("1.5.6", Some("game_too_old")),
            ("1.6.9", Some("game_too_old")),
            ("1.6.14", None),
            ("1.6.15", None),
            ("", None),
        ] {
            let dir = root.path().join(format!("v{version}"));
            game(&dir, version);
            assert_eq!(code(&dir), expected, "version {version:?}");
        }
    }

    #[test]
    fn search_stops_at_the_depth_and_skips_system_folders() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let found = root.join("a/b/c/game");
        game(&found, "");
        game(&found.join("inside"), "");
        game(&root.join("a/b/c/d/too deep"), "");
        for skipped in ["Windows", "windows.OLD", "APPDATA", "node_modules", "$Recycle.Bin", ".hidden"] {
            game(&root.join(skipped).join("game"), "");
        }
        assert_eq!(walk(&[root]), [found]);
        assert!(search(vec![root.to_path_buf()], 4, Instant::now() + Duration::ZERO).is_empty());
    }

    #[test]
    fn a_root_below_another_adds_no_duplicate() {
        let temp = tempdir().unwrap();
        let home = temp.path().join("Users/me");
        game(&home.join("game"), "");
        assert_eq!(walk(&[temp.path(), &home]).len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn search_does_not_follow_junctions() {
        let outside = tempdir().unwrap();
        game(&outside.path().join("game"), "");
        let root = tempdir().unwrap();
        let link = root.path().join("link");
        let made = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(outside.path()).output().unwrap();
        assert!(made.status.success() && is_game_dir(&link.join("game")));
        assert!(walk(&[root.path()]).is_empty());
    }
}
