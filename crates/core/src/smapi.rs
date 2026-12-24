//! SMAPI detection, installation and update checks.

use std::{
    fs::{self, File},
    io,
    path::Path,
};

use serde::Deserialize;
use serde_json::json;

use crate::{
    Error, Result, game,
    index::{Index, Release, SmapiRelease},
    install::{self, bad},
    mods::{self, BUNDLED, InstalledMod, Tx},
    net, version,
};

const API: &str = "https://smapi.io/api/v4.0.0/mods";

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

pub fn installed_version(game_dir: &Path) -> Option<String> {
    let dll = fs::read(game_dir.join("StardewModdingAPI.dll")).ok()?;
    let key: Vec<u8> = "ProductVersion".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let start = dll.windows(key.len()).position(|w| w == key)? + key.len();
    let value: Vec<u16> = dll[start..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .skip_while(|&c| c == 0)
        .take_while(|&c| c != 0)
        .collect();
    let value = String::from_utf16(&value).ok()?;
    let version = value.split('+').next()?;
    (!version.is_empty()).then(|| version.to_owned())
}

/// The official manual-install steps: the official installer needs a real console.
pub fn install(game_dir: &Path, release: &SmapiRelease, progress: &dyn Fn(u64, u64)) -> Result<()> {
    if !game::is_game_dir(game_dir) {
        return Err(Error::new("not_a_game_dir", game_dir.display().to_string()));
    }
    let tx = Tx::new(&game_dir.join("Mods"))?;
    let installer = tx.scratch.join("installer.zip");
    net::download(&release.url, &installer, release.size, Some(&release.sha256), progress)?;
    apply(game_dir, &installer, tx)
}

/// All or nothing: replaced files go to `tx`'s scratch folder.
fn apply(game_dir: &Path, installer: &Path, mut tx: Tx) -> Result<()> {
    let data = tx.scratch.join("install.dat");
    let mut zip = zip::ZipArchive::new(File::open(installer)?).map_err(bad)?;
    let name = zip
        .file_names()
        .filter_map(|n| n.ok())
        .find(|n| n.replace('\\', "/").ends_with("internal/windows/install.dat"))
        .map(|n| n.into_owned())
        .ok_or_else(|| bad("no internal/windows/install.dat"))?;
    io::copy(&mut zip.by_name(&name).map_err(bad)?, &mut File::create(&data)?)?;
    let new = tx.scratch.join("new");
    install::extract_zip(&data, &new)?;

    let config = game_dir.join("smapi-internal/config.user.json");
    if config.is_file() {
        fs::create_dir_all(new.join("smapi-internal"))?;
        fs::copy(config, new.join("smapi-internal/config.user.json"))?;
    }

    let old = ["deps.json", "dll", "exe", "exe.config", "pdb", "runtimeconfig.json", "xml"]
        .map(|e| format!("StardewModdingAPI.{e}"));
    for name in old.iter().map(String::as_str).chain(["smapi-internal", "steam_appid.txt"]) {
        let path = game_dir.join(name);
        if path.exists() {
            tx.discard(&path)?;
        }
    }
    for entry in fs::read_dir(&new)? {
        let entry = entry?;
        if entry.file_name().eq_ignore_ascii_case("Mods") {
            continue;
        }
        let target = game_dir.join(entry.file_name());
        if target.exists() {
            tx.discard(&target)?;
        }
        tx.rename(&entry.path(), &target)?;
    }
    let deps = fs::read(game_dir.join("Stardew Valley.deps.json"))?;
    let target = game_dir.join("StardewModdingAPI.deps.json");
    if target.exists() {
        tx.discard(&target)?;
    }
    tx.write(&target, &deps)?;

    let mods_dir = game_dir.join("Mods");
    let installed = mods::scan(&mods_dir)?;
    let mut bundled = Vec::new();
    if new.join("Mods").is_dir() {
        mods::walk(&new.join("Mods"), Path::new(""), false, &mut bundled);
    }
    for fresh in bundled.iter().filter(|m| BUNDLED.iter().any(|b| b.eq_ignore_ascii_case(&m.id))) {
        let current = mods::find(&installed, &fresh.id);
        // Never on top of someone else's folder of the same name.
        let folder = match current {
            Some(m) => m.folder.clone(),
            None => install::free_folder(&mods_dir, &fresh.folder)?,
        };
        // SMAPI refuses to load duplicate IDs, so every other copy goes too.
        for copy in installed.iter().filter(|m| m.id.eq_ignore_ascii_case(&fresh.id)) {
            tx.discard(&mods_dir.join(&copy.folder))?;
        }
        tx.rename(&new.join("Mods").join(&fresh.folder), &mods_dir.join(folder))?;
    }
    tx.commit();
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiMod {
    id: String,
    suggested_update: Option<Suggestion>,
}

#[derive(Deserialize)]
struct Suggestion {
    version: String,
    url: String,
}

fn checkable(installed: &[InstalledMod]) -> impl Iterator<Item = &InstalledMod> {
    installed.iter().filter(|m| m.problem.is_none() && !m.bundled)
}

pub fn updates(
    installed: &[InstalledMod],
    index: &Index,
    smapi_version: &str,
    game_version: &str,
) -> Result<Vec<Update>> {
    let mods: Vec<_> = checkable(installed)
        .map(|m| json!({ "id": m.id, "updateKeys": m.update_keys, "installedVersion": api_version(&m.version) }))
        .collect();
    if mods.is_empty() {
        return Ok(Vec::new());
    }
    let body = json!({
        "mods": mods,
        "apiVersion": smapi_version,
        "gameVersion": game_version,
        "platform": "Windows",
        "includeExtendedMetadata": false,
    });
    let answer: Vec<ApiMod> = net::post_json(API, &body, &[])?;
    Ok(merge(installed, index, &answer))
}

/// The updates the index alone knows of, for when smapi.io cannot be reached.
pub fn index_updates(installed: &[InstalledMod], index: &Index) -> Vec<Update> {
    merge(installed, index, &[])
}

/// `version` when smapi.io accepts it, else empty: one it rejects empties the whole answer.
fn api_version(version: &str) -> &str {
    let tags = |s: &str| s.split('.').all(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let number = |s: &str| s.parse::<i32>().is_ok_and(|n| n >= 0 && n.to_string() == s);
    let (rest, build) = version.trim().split_once('+').map_or((version.trim(), None), |(r, b)| (r, Some(b)));
    let (core, pre) = rest.split_once('-').map_or((rest, None), |(c, p)| (c, Some(p)));
    let core_ok = (2..=3).contains(&core.split('.').count()) && core.split('.').all(number);
    if core_ok && pre.is_none_or(tags) && build.is_none_or(tags) { version } else { "" }
}

/// The higher of SMAPI's suggestion and the index release, when newer than what is installed.
fn merge(installed: &[InstalledMod], index: &Index, answer: &[ApiMod]) -> Vec<Update> {
    let mut updates: Vec<Update> = Vec::new();
    for m in checkable(installed) {
        if updates.iter().any(|u| u.id.eq_ignore_ascii_case(&m.id)) {
            continue;
        }
        // A second, newer copy of the same ID means this one is not the one in use.
        if mods::find(installed, &m.id).is_some_and(|used| used.folder != m.folder) {
            continue;
        }
        let suggested = answer
            .iter()
            .find(|a| a.id.eq_ignore_ascii_case(&m.id))
            .and_then(|a| a.suggested_update.as_ref())
            .filter(|s| version::newer(&s.version, &m.version));
        let release = index
            .release(&m.id)
            .filter(|r| index.installable(r) && version::newer(&r.version, &m.version));
        let (version, source) = match (release, suggested) {
            (Some(r), s) if s.is_none_or(|s| !version::newer(&s.version, &r.version)) => {
                (r.version.clone(), Source::Github(Box::new(r.clone())))
            }
            (_, Some(s)) => {
                let source = nexus_id(&s.url).map_or_else(|| Source::Url(s.url.clone()), Source::Nexus);
                (s.version.clone(), source)
            }
            _ => continue,
        };
        updates.push(Update {
            id: m.id.clone(),
            name: m.name.clone(),
            installed: m.version.clone(),
            version,
            source,
        });
    }
    updates
}

fn nexus_id(url: &str) -> Option<u32> {
    let (_, rest) = url.split_once("nexusmods.com/stardewvalley/mods/")?;
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        install::tests::{index, zip_bytes},
        mods::tests::{manifest, put},
    };

    fn read(path: std::path::PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn reads_the_product_version() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed_version(dir.path()), None);
        let bytes: Vec<u8> = "junk ProductVersion\0\x004.5.2+abc\0 more".encode_utf16().flat_map(u16::to_le_bytes).collect();
        fs::write(dir.path().join("StardewModdingAPI.dll"), bytes).unwrap();
        assert_eq!(installed_version(dir.path()).as_deref(), Some("4.5.2"));
    }

    #[test]
    fn installs_twice_into_a_fake_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        put(&game, "Stardew Valley.dll", "");
        put(&game, "Stardew Valley.deps.json", "deps");
        put(&game, "Mods/Group/CC/manifest.json", &manifest("SMAPI.ConsoleCommands", "1.0"));
        put(&game, "Mods/Mine/manifest.json", &manifest("mine", "1.0"));
        put(&game, "Mods/SaveBackup/Theirs/manifest.json", &manifest("theirs", "1.0"));

        let installer = |version: &str| {
            let commands = manifest("SMAPI.ConsoleCommands", version);
            let backup = manifest("SMAPI.SaveBackup", version);
            let data = zip_bytes(&[
                ("StardewModdingAPI.exe", version.as_bytes()),
                ("smapi-internal/core.dll", version.as_bytes()),
                ("steam_appid.txt", b"413150"),
                ("Mods/ConsoleCommands/manifest.json", commands.as_bytes()),
                ("Mods/SaveBackup/manifest.json", backup.as_bytes()),
            ]);
            let path = dir.path().join("installer.zip");
            fs::write(&path, zip_bytes(&[("SMAPI installer/internal/windows/install.dat", &data)])).unwrap();
            path
        };
        let run = |zip: std::path::PathBuf| apply(&game, &zip, Tx::new(&game.join("Mods")).unwrap());

        run(installer("1.0")).unwrap();
        put(&game, "smapi-internal/config.user.json", "mine");
        put(&game, "smapi-internal/stale.dll", "");
        put(&game, "StardewModdingAPI.pdb", "");
        run(installer("2.0")).unwrap();

        assert_eq!(read(game.join("StardewModdingAPI.exe")), "2.0");
        assert_eq!(read(game.join("StardewModdingAPI.deps.json")), "deps");
        assert_eq!(read(game.join("smapi-internal/core.dll")), "2.0");
        assert_eq!(read(game.join("smapi-internal/config.user.json")), "mine");
        assert!(!game.join("smapi-internal/stale.dll").exists() && !game.join("StardewModdingAPI.pdb").exists());
        let found = mods::scan(&game.join("Mods")).unwrap();
        let folders: Vec<String> = found.iter().map(|m| m.folder.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(folders, ["Group/CC", "Mine", "SaveBackup/Theirs", "SaveBackup (2)"]);
        assert_eq!(found[0].version, "2.0");
    }

    #[test]
    fn sends_only_versions_smapi_accepts() {
        for ok in ["1.0", "2.9.1", "1.0.0-beta.1", "1.0-rc-1+a.b"] {
            assert_eq!(api_version(ok), ok);
        }
        for bad in ["", "abc", "1", "v1.0.0", "1.0.0.0", "1.05", "1.0.0-beta_2", "1.0.0-"] {
            assert_eq!(api_version(bad), "", "{bad}");
        }
    }

    #[test]
    fn merges_suggestions_with_index_releases() {
        let dir = tempfile::tempdir().unwrap();
        for id in ["tie", "nexus", "url", "current", "github"] {
            put(dir.path(), &format!("{id}/manifest.json"), &manifest(id, "1.0"));
        }
        let installed = mods::scan(dir.path()).unwrap();
        let release = |id: &str, version: &str| {
            serde_json::from_value::<Release>(json!({
                "id": id, "name": id, "author": "", "description": "", "version": version, "repo": "", "tag": "",
                "asset": "", "url": "", "size": 0, "published": "", "dependencies": []
            }))
            .unwrap()
        };
        let index = index(
            vec![release("tie", "2.0"), release("nexus", "1.5"), release("current", "1.0"), release("github", "1.1")],
            Vec::new(),
        );
        let suggestion = |id: &str, version: &str, url: &str| ApiMod {
            id: id.into(),
            suggested_update: Some(Suggestion { version: version.into(), url: url.into() }),
        };
        let answer = [
            suggestion("tie", "2.0", "https://www.nexusmods.com/stardewvalley/mods/1"),
            suggestion("nexus", "2.0", "https://www.nexusmods.com/stardewvalley/mods/1915?tab=files"),
            suggestion("url", "3.0", "https://example.com/x"),
        ];
        let got: Vec<String> = merge(&installed, &index, &answer)
            .into_iter()
            .map(|u| {
                let source = match u.source {
                    Source::Github(_) => "github".to_owned(),
                    Source::Nexus(n) => format!("nexus {n}"),
                    Source::Url(url) => url,
                };
                format!("{} {} {source}", u.id, u.version)
            })
            .collect();
        assert_eq!(got, ["github 1.1 github", "nexus 2.0 nexus 1915", "tie 2.0 github", "url 3.0 https://example.com/x"]);
    }
}
