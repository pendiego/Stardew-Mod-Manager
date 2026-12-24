//! The only code that replaces user files.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use crate::{
    Error, Result,
    index::{Index, Release},
    manifest::Dependency,
    mods::{self, InstalledMod, PRIVATE_DIR, Tx},
    version,
};

// `unrar_sys` calls the Windows crypto API without linking it.
#[cfg(windows)]
#[link(name = "advapi32")]
unsafe extern "system" {}

/// Uncompressed limit of one archive.
const MAX_SIZE: u64 = 4 << 30;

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
    /// IDs installed but disabled; enable them after installing.
    pub enable: Vec<String>,
    pub unknown: Vec<String>,
}

fn unsafe_path(p: &Path) -> bool {
    p.is_absolute()
        || p.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir))
        || p.to_string_lossy().replace('\\', "/").split('/').any(|s| {
            // Windows drops trailing dots and spaces, which turns ".. " into "..".
            s.contains(':') || (s != "." && !s.is_empty() && s.trim_end_matches(['.', ' ']).is_empty())
        })
}

pub(crate) fn bad(e: impl ToString) -> Error {
    Error::new("bad_archive", e.to_string())
}

fn unsafe_entry(name: impl ToString) -> Error {
    Error::new("unsafe_archive", name.to_string())
}

/// Takes `size` from the uncompressed budget.
fn spend(left: &mut u64, size: u64) -> Result<()> {
    *left = left.checked_sub(size).ok_or_else(|| unsafe_entry("more than 4 GiB uncompressed"))?;
    Ok(())
}

pub fn extract(archive: &Path, out: &Path) -> Result<()> {
    let extension = archive.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "zip" => extract_zip(archive, out),
        "7z" => extract_7z(archive, out),
        "rar" => extract_rar(archive, out),
        _ => Err(Error::new("unsupported_archive", archive.file_name().unwrap_or_default().to_string_lossy())),
    }?;
    reject_links(out)
}

/// Also used for SMAPI's `install.dat`, so it does not look at the extension.
pub(crate) fn extract_zip(archive: &Path, out: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(bad)?;
    fs::create_dir_all(out)?;
    let mut left = MAX_SIZE;
    for n in 0..zip.len() {
        let entry = zip.by_index(n).map_err(bad)?;
        let name = entry.name().map_err(bad)?.replace('\\', "/");
        if unsafe_path(Path::new(&name)) || entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            return Err(unsafe_entry(name));
        }
        let path = out.join(&name);
        if name.ends_with('/') {
            fs::create_dir_all(path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Counted while writing: the sizes in the headers can lie.
        let mut file = File::create(path)?;
        let written = io::copy(&mut entry.take(left + 1), &mut file).map_err(|e| match e.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof => bad(e),
            _ => e.into(),
        })?;
        spend(&mut left, written)?;
    }
    Ok(())
}

fn extract_7z(archive: &Path, out: &Path) -> Result<()> {
    let mut left = MAX_SIZE;
    let mut refused = None;
    let result = sevenz_rust2::decompress_file_with_extract_fn(archive, out, |entry, reader, dest| {
        let check = if unsafe_path(Path::new(entry.name())) {
            Err(unsafe_entry(entry.name()))
        } else {
            spend(&mut left, entry.size())
        };
        if let Err(e) = check {
            refused = Some(e);
            return Ok(false);
        }
        sevenz_rust2::default_entry_extract_fn(entry, reader, dest)
    });
    match refused {
        Some(e) => Err(e),
        None => result.map_err(bad),
    }
}

fn extract_rar(archive: &Path, out: &Path) -> Result<()> {
    let mut rar = unrar::Archive::new(archive).open_for_processing().map_err(bad)?;
    fs::create_dir_all(out)?;
    let mut left = MAX_SIZE;
    while let Some(header) = rar.read_header().map_err(bad)? {
        let entry = header.entry();
        if unsafe_path(&entry.filename) || entry.file_attr & 0o170000 == 0o120000 {
            return Err(unsafe_entry(entry.filename.display()));
        }
        spend(&mut left, entry.unpacked_size)?;
        rar = header.extract_with_base(out).map_err(bad)?;
    }
    Ok(())
}

fn reject_links(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(unsafe_entry(entry.path().display()));
        }
        if kind.is_dir() {
            reject_links(&entry.path())?;
        }
    }
    Ok(())
}

/// Installs every mod in the archive; all or nothing. Returns the installed mods.
pub fn install_archive(archive: &Path, mods_dir: &Path) -> Result<Vec<InstalledMod>> {
    let mut tx = Tx::new(mods_dir)?;
    let unpacked = tx.scratch.join("new");
    extract(archive, &unpacked)?;

    // The archive root may hold a readme or licence beside the mod folder.
    let at_root = fs::read_dir(&unpacked)?.flatten().any(|e| e.file_name().eq_ignore_ascii_case("manifest.json"));
    let mut found = Vec::new();
    if at_root {
        mods::walk(&unpacked, Path::new(""), false, &mut found);
    } else {
        found = mods::scan(&unpacked)?;
    }
    let mut ids = HashSet::new();
    found.retain(|m| m.problem.is_none() && ids.insert(m.id.to_ascii_lowercase()));
    if found.is_empty() {
        let name = archive.file_name().unwrap_or_default().to_string_lossy();
        let invalid = if mods::has_xnb(&unpacked)? { "xnb_mod" } else { "no_manifest" };
        return Err(Error::new(invalid, name));
    }

    let installed = mods::scan(mods_dir)?;
    let single = found.len() == 1;
    for root in &mut found {
        let source = unpacked.join(&root.folder);
        if let Some(old) = mods::find(&installed, &root.id) {
            // Carried over before the move, while nothing of the user's has changed yet.
            let config = mods_dir.join(&old.folder).join("config.json");
            if config.is_file() {
                fs::copy(config, source.join("config.json"))?;
            }
            mods::back_up(&mut tx, mods_dir, old)?;
            (root.folder, root.enabled) = (old.folder.clone(), old.enabled);
        } else {
            let wanted = match root.folder.file_name() {
                None => PathBuf::from(mods::sanitize(&root.name)),
                Some(last) if single => PathBuf::from(last),
                Some(_) => root.folder.clone(),
            };
            root.folder = free_folder(mods_dir, &wanted)?;
            root.enabled = !root.folder.iter().any(|p| p.to_string_lossy().starts_with('.'));
        }
        tx.rename(&source, &mods_dir.join(&root.folder))?;
    }
    tx.commit();
    Ok(found)
}

/// `wanted`, with ` (2)` added wherever a name is taken: by anything for the mod's own folder, and
/// by something SMAPI would not search inside for its parents.
pub(crate) fn free_folder(mods_dir: &Path, wanted: &Path) -> Result<PathBuf> {
    let parts: Vec<String> = wanted.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let mut folder = PathBuf::new();
    for (i, part) in parts.iter().enumerate() {
        let leaf = i + 1 == parts.len();
        let mut name = part.clone();
        let mut n = 1;
        loop {
            let path = mods_dir.join(&folder).join(&name);
            // A disabled twin would block enabling later.
            let twin = mods_dir.join(&folder).join(format!(".{name}"));
            let taken = if leaf {
                path.exists() || twin.exists()
            } else {
                path.exists() && !is_group(&path)?
            };
            if !taken && !name.eq_ignore_ascii_case(PRIVATE_DIR) {
                break;
            }
            n += 1;
            name = format!("{part} ({n})");
        }
        folder.push(name);
    }
    Ok(folder)
}

/// Whether the scan would look for mods below `dir`.
fn is_group(dir: &Path) -> Result<bool> {
    if !dir.is_dir() {
        return Ok(false);
    }
    let mut found = Vec::new();
    mods::walk(dir, Path::new("x"), false, &mut found);
    // A group reports only what is below it, or nothing.
    Ok(found.iter().all(|m| m.folder != Path::new("x")))
}

/// Resolves `roots` and their required dependencies. `anyway` installs a root's GitHub release even
/// when it is not `installable`. To update a mod, pass it with `min_version` set to the new version.
pub fn plan(roots: &[Dependency], anyway: bool, installed: &[InstalledMod], index: &Index) -> InstallPlan {
    let mut planner = Planner { roots, anyway, installed, index, seen: HashSet::new(), plan: InstallPlan::default() };
    for root in roots {
        planner.visit(root);
    }
    planner.plan
}

struct Planner<'a> {
    roots: &'a [Dependency],
    anyway: bool,
    installed: &'a [InstalledMod],
    index: &'a Index,
    seen: HashSet<(String, Option<String>)>,
    plan: InstallPlan,
}

impl Planner<'_> {
    /// Depth-first and post-order, so dependencies come first; `seen` breaks cycles.
    fn visit(&mut self, wanted: &Dependency) {
        // A stricter minimum seen later is a new question.
        if !self.seen.insert((wanted.id.to_ascii_lowercase(), wanted.min_version.clone())) {
            return;
        }
        let root = self.roots.iter().find(|r| r.id.eq_ignore_ascii_case(&wanted.id));
        let root_min = root.and_then(|r| r.min_version.as_deref());
        let new_enough = |have: &str| {
            version::at_least(have, wanted.min_version.as_deref()) && version::at_least(have, root_min)
        };
        let have = mods::find(self.installed, &wanted.id);
        if let Some(have) = have.filter(|m| new_enough(&m.version)) {
            if !have.enabled {
                self.visit_all(&have.dependencies);
                self.enable(&have.id);
            }
            return;
        }
        // Updating a disabled dependency keeps it disabled, so it has to be enabled as well.
        if let Some(have) = have.filter(|m| !m.enabled && root.is_none()) {
            self.enable(&have.id);
        }
        let index = self.index;
        let release = index.release(&wanted.id);
        let usable = release
            .filter(|r| (root.is_some() && self.anyway) || index.installable(r))
            .filter(|r| new_enough(&r.version));
        if let Some(release) = usable {
            self.visit_all(&release.dependencies);
            if !self.plan.github.iter().any(|r| r.url == release.url) {
                self.plan.github.push(release.clone());
            }
            return;
        }
        let info = index.info(&wanted.id);
        match info.and_then(|i| i.nexus).or_else(|| release.and_then(|r| r.nexus)) {
            Some(nexus) => {
                if !self.plan.nexus.iter().any(|d| d.nexus == nexus) {
                    let name = info.map(|i| i.name.clone()).or_else(|| release.map(|r| r.name.clone()));
                    let name = name.unwrap_or_else(|| wanted.id.clone());
                    self.plan.nexus.push(NexusDep { id: wanted.id.clone(), name, nexus });
                }
            }
            None => {
                if !self.plan.unknown.iter().any(|u| u.eq_ignore_ascii_case(&wanted.id)) {
                    self.plan.unknown.push(wanted.id.clone());
                }
            }
        }
    }

    fn enable(&mut self, id: &str) {
        if !self.plan.enable.iter().any(|e| e.eq_ignore_ascii_case(id)) {
            self.plan.enable.push(id.to_owned());
        }
    }

    fn visit_all(&mut self, dependencies: &[Dependency]) {
        for dependency in dependencies.iter().filter(|d| d.required) {
            self.visit(dependency);
        }
    }
}

/// Deletes leftovers of an interrupted install.
pub fn cleanup_tmp(mods_dir: &Path) {
    let Ok(entries) = fs::read_dir(mods_dir.join(PRIVATE_DIR).join("tmp")) else { return };
    for entry in entries.flatten() {
        // Kept folders hold files that a failed rollback could not put back.
        if !entry.path().join(mods::KEEP).exists() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use super::*;
    use crate::{
        index::{Compat, ModInfo, Package, SCHEMA},
        mods::tests::{manifest, put},
    };

    pub(crate) fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, contents) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn archive(dir: &Path, files: &[(&str, &str)]) -> PathBuf {
        let files: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (*n, c.as_bytes())).collect();
        let path = dir.join("mod.zip");
        fs::write(&path, zip_bytes(&files)).unwrap();
        path
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn tmp_is_empty(mods: &Path) -> bool {
        fs::read_dir(mods.join(PRIVATE_DIR).join("tmp")).map_or(true, |mut d| d.next().is_none())
    }

    fn folders(mods: &[InstalledMod]) -> Vec<String> {
        mods.iter().map(|m| m.folder.to_string_lossy().replace('\\', "/")).collect()
    }

    #[test]
    fn installs_at_archive_root_in_one_folder_and_as_a_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("Mods");
        let m = |id| manifest(id, "1.0");

        let zip = archive(dir.path(), &[("manifest.json", &m("Root: Mod"))]);
        assert_eq!(folders(&install_archive(&zip, &mods).unwrap()), ["Root_ Mod"]);

        let zip = archive(dir.path(), &[("LICENSE", ""), ("Wrap/One/manifest.json", &m("one"))]);
        assert_eq!(folders(&install_archive(&zip, &mods).unwrap()), ["One"]);

        put(&mods, "Pack/A/manifest.json", &m("someone.else"));
        let zip = archive(dir.path(), &[("Pack/A/manifest.json", &m("a")), ("Pack/B/manifest.json", &m("b"))]);
        assert_eq!(folders(&install_archive(&zip, &mods).unwrap()), ["Pack/A (2)", "Pack/B"]);

        assert_eq!(mods::scan(&mods).unwrap().len(), 5);
        assert!(tmp_is_empty(&mods));
    }

    #[test]
    fn update_keeps_config_and_disabled_state() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("Mods");
        put(&mods, "Group/.Mine/manifest.json", &manifest("x.a", "1.0"));
        put(&mods, "Group/.Mine/config.json", "mine");
        put(&mods, "Group/.Mine/stale.dll", "");

        let zip = archive(
            dir.path(),
            &[("A/manifest.json", &manifest("X.A", "2.0")), ("A/config.json", "default")],
        );
        let done = install_archive(&zip, &mods).unwrap();
        assert_eq!(folders(&done), ["Group/.Mine"]);
        assert!(!done[0].enabled);
        assert_eq!(read(mods.join("Group/.Mine/config.json")), "mine");
        assert!(!mods.join("Group/.Mine/stale.dll").exists());

        mods::restore(&mods, &mods::backup_key(&done[0].id, &done[0].folder)).unwrap();
        assert_eq!(mods::scan(&mods).unwrap()[0].version, "1.0");
        assert!(mods.join("Group/.Mine/stale.dll").exists());
    }

    #[cfg(windows)]
    #[test]
    fn rolls_back_when_the_second_root_fails() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("Mods");
        let zip = |version| {
            let (a, b, c) = (manifest("a", version), manifest("b", version), manifest("c", version));
            archive(dir.path(), &[("P/A/manifest.json", &a), ("P/C/manifest.json", &c), ("P/Z/manifest.json", &b)])
        };
        install_archive(&zip("1.0"), &mods).unwrap();
        install_archive(&zip("1.5"), &mods).unwrap();
        fs::remove_dir_all(mods.join("P/C")).unwrap();
        put(&mods, "P/A/config.json", "mine");
        put(&mods, "P/Z/mod.dll", "");

        // Like a running game: the second existing mod cannot be moved. The scan never opens the DLL,
        // so the first mod is already replaced when the install fails.
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(mods.join("P/Z/mod.dll")).unwrap();
        assert_eq!(install_archive(&zip("2.0"), &mods).unwrap_err().code, "game_running");
        drop(lock);

        let found = mods::scan(&mods).unwrap();
        assert_eq!(folders(&found), ["P/A", "P/Z"]);
        assert!(found.iter().all(|m| m.version == "1.5"));
        assert_eq!(read(mods.join("P/A/config.json")), "mine");
        // The older backups survive the failed attempt.
        assert!(mods::backups(&mods).iter().all(|b| b.version == "1.0"));
        assert_eq!(mods::backups(&mods).len(), 3);
        assert!(tmp_is_empty(&mods));
    }

    #[test]
    fn rejects_traversal_and_bad_archives() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("game/Mods");
        for name in ["../../escape.txt", "a/..\\..\\..\\..\\escape.txt", "/escape.txt", "C:/escape.txt", ".. /x"] {
            let zip = archive(dir.path(), &[("manifest.json", &manifest("a", "1")), (name, "boom")]);
            assert_eq!(install_archive(&zip, &mods).unwrap_err().code, "unsafe_archive", "{name}");
        }
        assert!(!dir.path().join("escape.txt").exists() && !dir.path().join("game/escape.txt").exists());

        let zip = archive(dir.path(), &[("Content/x.xnb", "")]);
        assert_eq!(install_archive(&zip, &mods).unwrap_err().code, "xnb_mod");
        let zip = archive(dir.path(), &[("readme.txt", "")]);
        assert_eq!(install_archive(&zip, &mods).unwrap_err().code, "no_manifest");
        fs::write(&zip, "not a zip").unwrap();
        assert_eq!(install_archive(&zip, &mods).unwrap_err().code, "bad_archive");
        assert!(mods::scan(&mods).unwrap().is_empty());
        assert!(tmp_is_empty(&mods));
    }

    fn dep(id: &str) -> Dependency {
        Dependency { id: id.into(), min_version: None, required: true }
    }

    fn release(id: &str, deps: &[&str]) -> Release {
        Release {
            id: id.into(),
            name: id.into(),
            author: String::new(),
            description: String::new(),
            version: "1.0".into(),
            repo: String::new(),
            tag: String::new(),
            asset: String::new(),
            url: format!("https://x/{id}.zip"),
            size: 1,
            sha256: None,
            published: String::new(),
            nexus: None,
            dependencies: deps.iter().map(|d| dep(d)).collect(),
            min_smapi: None,
        }
    }

    pub(crate) fn index(releases: Vec<Release>, mods: Vec<ModInfo>) -> Index {
        Index { schema: SCHEMA, generated_at: 0, smapi: Package::default(), mods, releases }
    }

    #[test]
    fn plans_stricter_minimums_and_enables_updated_disabled_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".C/manifest.json", &manifest("c", "1.0"));
        put(dir.path(), "D/manifest.json", &manifest("d", "1.0"));
        let mut b = release("b", &["c", "d"]);
        for dependency in &mut b.dependencies {
            dependency.min_version = Some("2.0".into());
        }
        let (mut c, mut d) = (release("c", &[]), release("d", &[]));
        (c.version, d.version) = ("2.0".into(), "2.0".into());
        let index = index(vec![release("a", &["c", "d", "b"]), b, c, d], Vec::new());
        let plan = plan(&[dep("a")], false, &mods::scan(dir.path()).unwrap(), &index);
        let ids: Vec<&str> = plan.github.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["c", "d", "b", "a"]);
        assert_eq!(plan.enable, ["c"]);
    }

    #[test]
    fn plans_transitive_cyclic_disabled_nexus_and_unknown_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path();
        put(mods, ".Off/manifest.json", r#"{"UniqueID":"off","Version":"1","Dependencies":[{"UniqueID":"under.off"}]}"#);
        put(mods, "On/manifest.json", &manifest("on", "1.0"));
        let mut shared = release("shared", &[]);
        shared.url = "https://x/c.zip".into();
        let index = index(
            vec![
                release("a", &["b", "off", "on", "paged", "ghost"]),
                release("b", &["c", "shared"]),
                release("c", &["a"]),
                release("under.off", &[]),
                shared,
            ],
            vec![ModInfo {
                ids: vec!["paged".into()],
                name: "Paged".into(),
                author: String::new(),
                nexus: Some(7),
                github: None,
                status: Compat::Ok,
                summary: None,
                broke_in: None,
                unofficial: None,
            }],
        );
        let plan = plan(&[dep("A")], false, &mods::scan(mods).unwrap(), &index);
        let ids: Vec<&str> = plan.github.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["c", "b", "under.off", "a"]);
        assert_eq!(plan.enable, ["off"]);
        assert_eq!((plan.nexus[0].id.as_str(), plan.nexus[0].nexus), ("paged", 7));
        assert_eq!(plan.unknown, ["ghost"]);
    }
}
