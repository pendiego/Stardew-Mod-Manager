//! Installed mods, scanned like SMAPI's `ModScanner`.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Error, Result,
    manifest::{self, Dependency},
    version,
};

/// App-private folder inside `Mods`; SMAPI ignores dot folders.
pub const PRIVATE_DIR: &str = ".stardew-mod-manager";

/// Mods that SMAPI's own installer puts in `Mods`.
pub(crate) const BUNDLED: [&str; 2] = ["SMAPI.SaveBackup", "SMAPI.ConsoleCommands"];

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
    /// `no_manifest`, `xnb_mod` or `empty` for invalid folders, `io` for unreadable ones.
    pub problem: Option<&'static str>,
    /// Ships with SMAPI; hidden by the UI.
    pub bundled: bool,
}

#[derive(Debug, Clone)]
pub struct Backup {
    /// What `restore` takes; see [`backup_key`].
    pub key: String,
    /// Empty for an invalid folder.
    pub id: String,
    pub folder: PathBuf,
    pub version: String,
    pub size: u64,
}

/// `backup/<key>/meta.json`, next to the mod's `files`.
#[derive(Serialize, Deserialize)]
struct Meta {
    id: String,
    folder: PathBuf,
    version: String,
}

pub fn scan(mods_dir: &Path) -> Result<Vec<InstalledMod>> {
    let mut found = Vec::new();
    if !mods_dir.is_dir() {
        return Ok(found);
    }
    let (dirs, _) = list(mods_dir)?;
    for name in dirs.iter().filter(|n| searchable(n)) {
        walk(&mods_dir.join(name), Path::new(name), dotted(name), &mut found);
    }
    found.sort_by(|a, b| a.folder.cmp(&b.folder));
    Ok(found)
}

/// Adds the mod at `dir`, or the mods below it when it only groups folders.
pub(crate) fn walk(dir: &Path, folder: &Path, disabled: bool, found: &mut Vec<InstalledMod>) {
    // One unreadable folder must not hide every other mod.
    if try_walk(dir, folder, disabled, found).is_err() {
        found.push(InstalledMod { problem: Some("io"), ..blank(folder, disabled) });
    }
}

fn blank(folder: &Path, disabled: bool) -> InstalledMod {
    InstalledMod {
        id: String::new(),
        name: folder.file_name().unwrap_or_default().to_string_lossy().trim_start_matches('.').to_owned(),
        author: String::new(),
        version: String::new(),
        description: String::new(),
        folder: folder.to_owned(),
        enabled: !disabled,
        content_pack: false,
        dependencies: Vec::new(),
        update_keys: Vec::new(),
        problem: None,
        bundled: false,
    }
}

/// Fails only before adding anything to `found`.
fn try_walk(dir: &Path, folder: &Path, disabled: bool, found: &mut Vec<InstalledMod>) -> io::Result<()> {
    let (dirs, files) = list(dir)?;
    let mut entry = blank(folder, disabled);
    if let Some(file) = files.iter().find(|f| f.eq_ignore_ascii_case("manifest.json")) {
        match manifest::parse(&fs::read(dir.join(file))?) {
            Ok(m) => {
                entry.bundled = BUNDLED.iter().any(|b| b.eq_ignore_ascii_case(&m.id));
                entry.content_pack = m.content_pack_for.is_some();
                (entry.id, entry.name, entry.author, entry.version) = (m.id, m.name, m.author, m.version);
                (entry.description, entry.dependencies, entry.update_keys) =
                    (m.description, m.dependencies, m.update_keys);
            }
            Err(e) => entry.problem = Some(e.code),
        }
        found.push(entry);
        return Ok(());
    }
    let subdirs: Vec<&String> = dirs.iter().filter(|n| searchable(n)).collect();
    let loose = files.iter().any(|f| relevant(f));
    if !loose && !subdirs.is_empty() {
        for name in subdirs {
            walk(&dir.join(name), &folder.join(name), disabled || dotted(name), found);
        }
    } else if !disabled {
        // Dot folders such as `.git` are not broken mods.
        entry.problem = Some(if has_xnb(dir)? { "xnb_mod" } else if loose { "no_manifest" } else { "empty" });
        found.push(entry);
    }
    Ok(())
}

/// Names of the subfolders and files of `dir`, sorted.
fn list(dir: &Path) -> io::Result<(Vec<String>, Vec<String>)> {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir() { dirs.push(name) } else { files.push(name) }
    }
    dirs.sort();
    files.sort();
    Ok((dirs, files))
}

fn dotted(name: &str) -> bool {
    name.starts_with('.')
}

fn junk(name: &str) -> bool {
    ["__folder_managed_by_vortex", "__MACOSX", "mcs", "desktop.ini", "Thumbs.db"]
        .iter()
        .any(|j| j.eq_ignore_ascii_case(name))
}

pub(crate) fn searchable(name: &str) -> bool {
    !junk(name) && !name.eq_ignore_ascii_case(PRIVATE_DIR)
}

fn relevant(file: &str) -> bool {
    const IGNORED: &str = " doc docx md rtf txt bmp gif ico jpeg jpg png psd tif xcf rar zip 7z tar gz backup bak old url lnk ";
    let extension = Path::new(file).extension().and_then(OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
    !dotted(file) && !junk(file) && (extension.is_empty() || !IGNORED.contains(&format!(" {extension} ")))
}

pub(crate) fn has_xnb(dir: &Path) -> io::Result<bool> {
    let (dirs, files) = list(dir)?;
    if files.iter().any(|f| relevant(f) && f.to_ascii_lowercase().ends_with(".xnb")) {
        return Ok(true);
    }
    for name in dirs.iter().filter(|n| !junk(n)) {
        if has_xnb(&dir.join(name))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The installed copy of `id`, preferring an enabled one.
pub fn find<'a>(mods: &'a [InstalledMod], id: &str) -> Option<&'a InstalledMod> {
    let mut matches = mods.iter().filter(|m| m.problem.is_none() && m.id.eq_ignore_ascii_case(id));
    let first = matches.next()?;
    if first.enabled { Some(first) } else { Some(matches.find(|m| m.enabled).unwrap_or(first)) }
}

/// Required dependencies of enabled mods that no enabled mod satisfies, by dependent mod ID.
pub fn missing(mods: &[InstalledMod]) -> HashMap<String, Vec<Dependency>> {
    let active = || mods.iter().filter(|m| m.enabled && m.problem.is_none());
    let satisfied = |dep: &Dependency| {
        active().any(|m| m.id.eq_ignore_ascii_case(&dep.id) && version::at_least(&m.version, dep.min_version.as_deref()))
    };
    active()
        .filter_map(|m| {
            let lacking: Vec<Dependency> =
                m.dependencies.iter().filter(|d| d.required && !satisfied(d)).cloned().collect();
            (!lacking.is_empty()).then(|| (m.id.clone(), lacking))
        })
        .collect()
}

pub fn set_enabled(mods_dir: &Path, folder: &Path, on: bool) -> Result<()> {
    let parts: Vec<String> = folder.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let new_name = |i: usize| {
        let part = parts[i].as_str();
        if on {
            part.trim_start_matches('.').to_owned()
        } else if i + 1 == parts.len() && !dotted(part) {
            format!(".{part}")
        } else {
            part.to_owned()
        }
    };
    // Check every target first; children keep their names when a parent is renamed.
    let mut old = mods_dir.to_owned();
    for (i, part) in parts.iter().enumerate() {
        let target = old.join(new_name(i));
        old.push(part);
        if target != old && target.exists() {
            return Err(Error::new("folder_exists", target.display().to_string()));
        }
    }
    let mut tx = Tx::new(mods_dir)?;
    let mut current = mods_dir.to_owned();
    for (i, part) in parts.iter().enumerate() {
        let (from, to) = (current.join(part), current.join(new_name(i)));
        if from != to {
            tx.rename(&from, &to)?;
        }
        current = to;
    }
    tx.commit();
    Ok(())
}

/// Moves the mod or invalid folder at `folder` (relative to `Mods`) into a backup. Returns the key
/// that brings it back.
pub fn uninstall(mods_dir: &Path, folder: &Path) -> Result<String> {
    let installed = scan(mods_dir)?;
    let target = installed
        .iter()
        .find(|m| m.folder == folder)
        .ok_or_else(|| Error::new("io", format!("no mod in {}", folder.display())))?;
    let mut tx = Tx::new(mods_dir)?;
    let key = back_up(&mut tx, mods_dir, target)?;
    tx.commit();
    prune(mods_dir, &target.folder);
    Ok(key)
}

/// Removes group folders left empty by moving `folder` away.
fn prune(mods_dir: &Path, folder: &Path) {
    for parent in folder.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()) {
        if fs::remove_dir(mods_dir.join(parent)).is_err() {
            break;
        }
    }
}

fn backup_root(mods_dir: &Path) -> PathBuf {
    mods_dir.join(PRIVATE_DIR).join("backup")
}

/// Where the copy of mod `id` in `folder` is backed up: for the mods returned by `install_archive`,
/// this undoes the update.
pub fn backup_key(id: &str, folder: &Path) -> String {
    let parts: Vec<_> = folder.iter().map(|p| p.to_string_lossy()).collect();
    let full = format!("{id}\0{}", parts.join("/")).to_ascii_lowercase();
    let hash: String = Sha256::digest(full.as_bytes())[..8].iter().map(|b| format!("{b:02x}")).collect();
    let label = if id.is_empty() { parts.last().map_or("", |p| p) } else { id };
    let label: String = sanitize(&label.to_ascii_lowercase()).chars().take(40).collect();
    format!("{label}-{hash}")
}

/// Moves a mod into its backup slot, replacing the older backup of that slot once `tx` commits.
pub(crate) fn back_up(tx: &mut Tx, mods_dir: &Path, target: &InstalledMod) -> Result<String> {
    let key = backup_key(&target.id, &target.folder);
    let slot = backup_root(mods_dir).join(&key);
    if slot.exists() {
        tx.discard(&slot)?;
    }
    tx.create_dir(&slot)?;
    let meta = Meta { id: target.id.clone(), folder: target.folder.clone(), version: target.version.clone() };
    let json = serde_json::to_vec(&meta).map_err(|e| Error::new("io", e.to_string()))?;
    tx.write(&slot.join("meta.json"), &json)?;
    // Straight into the backup, so a crash cannot leave the user's copy in `tmp`.
    tx.rename(&mods_dir.join(&target.folder), &slot.join("files"))?;
    Ok(key)
}

/// Fails when the slot does not hold what its name says.
fn read_meta(mods_dir: &Path, key: &str) -> Result<Meta> {
    let bytes = fs::read(backup_root(mods_dir).join(key).join("meta.json"))?;
    let meta: Meta = serde_json::from_slice(&bytes).map_err(|e| Error::new("io", e.to_string()))?;
    if backup_key(&meta.id, &meta.folder) != key {
        return Err(Error::new("io", format!("backup {key} holds another mod")));
    }
    Ok(meta)
}

/// Brings back a backup made by `uninstall` or by an update. A copy of the same mod now in that
/// folder takes its place in the backup, so nothing is deleted except the restored slot.
pub fn restore(mods_dir: &Path, key: &str) -> Result<()> {
    let meta = read_meta(mods_dir, key)?;
    let installed = scan(mods_dir)?;
    let target = mods_dir.join(&meta.folder);
    let mut tx = Tx::new(mods_dir)?;
    let old = tx.discard(&backup_root(mods_dir).join(key))?;
    let current = installed.iter().find(|m| {
        !m.id.is_empty()
            && m.id.eq_ignore_ascii_case(&meta.id)
            && m.folder.as_os_str().eq_ignore_ascii_case(meta.folder.as_os_str())
    });
    if let Some(current) = current {
        back_up(&mut tx, mods_dir, current)?;
    }
    tx.rename(&old.join("files"), &target)?;
    tx.commit();
    Ok(())
}

pub fn backups(mods_dir: &Path) -> Vec<Backup> {
    let Ok(entries) = fs::read_dir(backup_root(mods_dir)) else { return Vec::new() };
    let mut backups: Vec<Backup> = entries
        .flatten()
        .filter_map(|entry| {
            let key = entry.file_name().to_string_lossy().into_owned();
            let meta = read_meta(mods_dir, &key).ok()?;
            let size = size(&entry.path().join("files"));
            Some(Backup { key, id: meta.id, folder: meta.folder, version: meta.version, size })
        })
        .collect();
    backups.sort_by(|a, b| a.key.cmp(&b.key));
    backups
}

/// Bytes in `dir` and below; 0 when it does not exist.
pub fn size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

pub fn clear_backups(mods_dir: &Path) -> Result<()> {
    match fs::remove_dir_all(backup_root(mods_dir)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// A file or folder name from untrusted text. Never starts with a dot, which would disable it.
pub(crate) fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let s: String = s.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']).chars().take(80).collect();
    let s = s.trim_end_matches(['.', ' ']);
    if s.is_empty() { "mod".into() } else { s.into() }
}

/// Marks a scratch folder that `cleanup_tmp` must leave alone.
pub(crate) const KEEP: &str = "keep";

enum Undo {
    Move { from: PathBuf, to: PathBuf },
    Remove(PathBuf),
}

/// File operations that are all undone, newest first, unless [`Tx::commit`] is called.
pub(crate) struct Tx {
    /// Holds extracted and replaced files; deleted on drop.
    pub scratch: PathBuf,
    undo: Vec<Undo>,
    committed: bool,
}

impl Tx {
    pub fn new(mods_dir: &Path) -> Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let mut scratch = mods_dir.join(PRIVATE_DIR).join("tmp").join(name);
        // A kept folder of an earlier run can have the same process ID.
        while scratch.exists() {
            scratch.as_mut_os_string().push("x");
        }
        fs::create_dir_all(&scratch)?;
        Ok(Self { scratch, undo: Vec::new(), committed: false })
    }

    pub fn create_dir(&mut self, dir: &Path) -> Result<()> {
        if !dir.exists() {
            if let Some(parent) = dir.parent() {
                self.create_dir(parent)?;
            }
            fs::create_dir(dir)?;
            self.undo.push(Undo::Remove(dir.to_owned()));
        }
        Ok(())
    }

    /// Writes a file that must not exist yet.
    pub fn write(&mut self, file: &Path, bytes: &[u8]) -> Result<()> {
        self.undo.push(Undo::Remove(file.to_owned()));
        fs::write(file, bytes)?;
        Ok(())
    }

    /// Never overwrites.
    pub fn rename(&mut self, from: &Path, to: &Path) -> Result<()> {
        if to.symlink_metadata().is_ok() {
            return Err(Error::new("folder_exists", to.display().to_string()));
        }
        if let Some(parent) = to.parent() {
            self.create_dir(parent)?;
        }
        fs::rename(from, to)?;
        self.undo.push(Undo::Move { from: from.to_owned(), to: to.to_owned() });
        Ok(())
    }

    /// Moves `path` into the scratch folder, so it is deleted only if everything succeeds.
    pub fn discard(&mut self, path: &Path) -> Result<PathBuf> {
        let to = self.scratch.join(format!("old-{}", self.undo.len()));
        self.rename(path, &to)?;
        Ok(to)
    }

    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        let mut restored = true;
        if !self.committed {
            for undo in self.undo.iter().rev() {
                match undo {
                    Undo::Move { from, to } => restored &= fs::rename(to, from).is_ok(),
                    // After a failed move, `meta.json` must stay with the files it describes.
                    Undo::Remove(path) if restored => {
                        let _ = if path.is_dir() { fs::remove_dir(path) } else { fs::remove_file(path) };
                    }
                    Undo::Remove(_) => {}
                }
            }
        }
        if restored {
            let _ = fs::remove_dir_all(&self.scratch);
        } else {
            // User files may still be in here. A marker can be written even while one is locked.
            let _ = fs::write(self.scratch.join(KEEP), "");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn put(root: &Path, file: &str, contents: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    pub(crate) fn manifest(id: &str, version: &str) -> String {
        format!(r#"{{"Name":"{id}","UniqueID":"{id}","Version":"{version}"}}"#)
    }

    fn folders(mods: &[InstalledMod]) -> Vec<(String, bool, Option<&'static str>)> {
        mods.iter().map(|m| (m.folder.to_string_lossy().replace('\\', "/"), m.enabled, m.problem)).collect()
    }

    #[test]
    fn scans_nested_disabled_and_invalid_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "A/MANIFEST.JSON", &manifest("a", "1.0"));
        put(root, "A/inner/manifest.json", &manifest("never", "1.0"));
        put(root, "Group/readme.txt", "");
        put(root, "Group/.B/manifest.json", &manifest("b", "1.0"));
        put(root, "Group/.git/config", "");
        put(root, "Loose/code.dll", "");
        put(root, "Old/Content/x.xnb", "");
        put(root, ".stardew-mod-manager/backup/a/files/manifest.json", &manifest("a", "0.9"));
        fs::create_dir(root.join("Nothing")).unwrap();
        let found = scan(root).unwrap();
        assert_eq!(
            folders(&found),
            [
                ("A".into(), true, None),
                ("Group/.B".into(), false, None),
                ("Loose".into(), true, Some("no_manifest")),
                ("Nothing".into(), true, Some("empty")),
                ("Old/Content".into(), true, Some("xnb_mod")),
            ]
        );
    }

    #[test]
    fn scan_carries_the_description_in_any_key_casing() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "A/manifest.json", r#"{"UNIQUEID":"a","dEsCrIpTiOn":"Does A","eNtRyDlL":"A.dll"}"#);
        assert_eq!(scan(dir.path()).unwrap()[0].description, "Does A");
    }

    #[test]
    fn toggles_inside_a_disabled_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, ".Group/.B/manifest.json", &manifest("b", "1.0"));
        set_enabled(root, Path::new(".Group/.B"), true).unwrap();
        assert_eq!(folders(&scan(root).unwrap()), [("Group/B".into(), true, None)]);
        set_enabled(root, Path::new("Group/B"), false).unwrap();
        assert_eq!(folders(&scan(root).unwrap()), [("Group/.B".into(), false, None)]);

        put(root, "Group/B/manifest.json", &manifest("c", "1.0"));
        assert_eq!(set_enabled(root, Path::new("Group/.B"), true).unwrap_err().code, "folder_exists");
        assert_eq!(scan(root).unwrap().len(), 2);
    }

    #[test]
    fn missing_needs_an_enabled_and_new_enough_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(
            root,
            "A/manifest.json",
            r#"{"UniqueID":"a","Version":"1","Dependencies":[
                {"UniqueID":"B","MinimumVersion":"2.0"},{"UniqueID":"c"},{"UniqueID":"d"},{"UniqueID":"e","IsRequired":false}]}"#,
        );
        put(root, "B/manifest.json", &manifest("b", "1.0"));
        put(root, ".C/manifest.json", &manifest("c", "1.0"));
        put(root, "D/manifest.json", &manifest("D", "1.0"));
        let lacking = missing(&scan(root).unwrap());
        assert_eq!(lacking["a"].iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["B", "c"]);
    }

    #[test]
    fn uninstall_then_restore() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "Group/A/manifest.json", &manifest("x.A", "1.0"));
        put(root, "Group/A/config.json", "mine");
        let key = uninstall(root, Path::new("Group/A")).unwrap();
        assert!(!root.join("Group").exists());
        let backup = &backups(root)[0];
        assert_eq!((backup.key.as_str(), backup.id.as_str(), backup.version.as_str()), (key.as_str(), "x.A", "1.0"));
        assert!(backup.size > 4);

        put(root, "Group/A/manifest.json", &manifest("x.A", "2.0"));
        restore(root, &key).unwrap();
        assert_eq!(scan(root).unwrap()[0].version, "1.0");
        assert_eq!(fs::read_to_string(root.join("Group/A/config.json")).unwrap(), "mine");
        // The replaced copy is now the backup.
        assert_eq!(backups(root)[0].version, "2.0");
    }

    #[test]
    fn undo_of_an_uninstall_leaves_other_copies_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "A/manifest.json", &manifest("a", "2.0"));
        put(root, ".A-old/manifest.json", &manifest("a", "1.0"));
        put(root, ".A-old/config.json", "old");
        put(root, "Loose/code.dll", "");
        let key = uninstall(root, Path::new("A")).unwrap();
        restore(root, &key).unwrap();
        assert_eq!(folders(&scan(root).unwrap())[..2], [(".A-old".into(), false, None), ("A".into(), true, None)]);
        assert!(root.join(".A-old/config.json").exists());

        // Uninstall takes the copy it is pointed at, and invalid folders too.
        let old = uninstall(root, Path::new(".A-old")).unwrap();
        let new = uninstall(root, Path::new("A")).unwrap();
        let loose = uninstall(root, Path::new("Loose")).unwrap();
        assert_eq!(backups(root).len(), 3);
        for key in [old, new, loose] {
            restore(root, &key).unwrap();
        }
        assert_eq!(scan(root).unwrap().len(), 3);
        assert!(backups(root).is_empty());
    }

    #[test]
    fn restore_never_overwrites_another_mod() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "A/manifest.json", &manifest("a", "1.0"));
        let key = uninstall(root, Path::new("A")).unwrap();
        put(root, "A/manifest.json", &manifest("other", "1.0"));
        assert_eq!(restore(root, &key).unwrap_err().code, "folder_exists");
        assert_eq!(scan(root).unwrap()[0].id, "other");
        assert_eq!(backups(root).len(), 1);
        clear_backups(root).unwrap();
        assert!(backups(root).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn failed_rollback_keeps_the_files_restorable() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "A/manifest.json", &manifest("a", "1.0"));
        put(root, "A/mod.dll", "");
        let mut tx = Tx::new(root).unwrap();
        let scratch = tx.scratch.clone();
        let key = back_up(&mut tx, root, &scan(root).unwrap()[0]).unwrap();
        let dll = backup_root(root).join(&key).join("files/mod.dll");
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(dll).unwrap();
        drop(tx);
        drop(lock);

        crate::install::cleanup_tmp(root);
        assert!(scratch.join(KEEP).exists());
        restore(root, &key).unwrap();
        assert!(root.join("A/mod.dll").exists());
    }
}
