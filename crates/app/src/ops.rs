//! Work on the `Mods` folder. Runs on the one thread that writes to it.

use std::{cell::Cell, path::Path};

use hub_core::{
    Error, Result,
    index::Index,
    install,
    manifest::Dependency,
    mods::{self, InstalledMod},
    net,
};

/// What changed, also when a later step failed.
#[derive(Debug, Default)]
pub struct Outcome {
    pub added: Vec<String>,
    /// Name and backup key.
    pub replaced: Vec<(String, String)>,
    pub error: Option<Error>,
}

/// Calls `report` with the percentage whenever it changes.
pub fn percent(report: impl Fn(i32)) -> impl Fn(u64, u64) {
    let last = Cell::new(-1);
    move |done, total| {
        let now = (done * 100).checked_div(total).unwrap_or(0).min(100) as i32;
        if last.replace(now) != now {
            report(now);
        }
    }
}

pub fn install_file(mods_dir: &Path, archive: &Path) -> Outcome {
    let mut outcome = Outcome::default();
    outcome.error = add(mods_dir, archive, &mut outcome).err().map(|mut e| {
        let name = archive.file_name().unwrap_or_default().to_string_lossy();
        if e.detail != name {
            e.detail = format!("{name}: {}", e.detail);
        }
        e
    });
    outcome
}

fn add(mods_dir: &Path, archive: &Path, outcome: &mut Outcome) -> Result<()> {
    let before = mods::scan(mods_dir)?;
    for m in install::install_archive(archive, mods_dir)? {
        if mods::find(&before, &m.id).is_some() {
            outcome.replaced.push((m.name, mods::backup_key(&m.id, &m.folder)));
        } else {
            outcome.added.push(m.name);
        }
    }
    Ok(())
}

/// Installs the GitHub part of the plan for `roots`. Plans again, because operations that were
/// queued before this one may have installed some of it.
pub fn install_roots(
    mods_dir: &Path,
    cache: &Path,
    roots: &[Dependency],
    anyway: bool,
    index: &Index,
    progress: &dyn Fn(&str, i32),
) -> Outcome {
    let mut outcome = Outcome::default();
    let mut run = || -> Result<()> {
        let plan = install::plan(roots, anyway, &mods::scan(mods_dir)?, index);
        let archive = cache.join("download.zip");
        for release in &plan.github {
            let report = percent(|p| progress(&release.url, p));
            net::download(&release.url, &archive, release.size, release.sha256.as_deref(), &report)?;
            let result = add(mods_dir, &archive, &mut outcome);
            let _ = std::fs::remove_file(&archive);
            result?;
        }
        enable(mods_dir, &plan.enable)
    };
    outcome.error = run().err();
    outcome
}

fn enable(mods_dir: &Path, ids: &[String]) -> Result<()> {
    for id in ids {
        // Scanned each time: enabling one mod can rename a folder that holds another.
        let installed: Vec<InstalledMod> = mods::scan(mods_dir)?;
        if let Some(m) = mods::find(&installed, id).filter(|m| !m.enabled) {
            mods::set_enabled(mods_dir, &m.folder, true)?;
        }
    }
    Ok(())
}

pub fn restore(mods_dir: &Path, keys: &[String]) -> Result<()> {
    keys.iter().rev().try_for_each(|key| mods::restore(mods_dir, key))
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write};

    use super::*;

    fn manifest(id: &str, version: &str) -> String {
        format!(r#"{{"Name":"{id}","Author":"a","Version":"{version}","Description":"","UniqueID":"{id}","EntryDll":"x.dll"}}"#)
    }

    #[test]
    fn an_update_from_a_file_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let mods_dir = dir.path().join("Mods");
        let archive = |version: &str| {
            let path = dir.path().join("mod.zip");
            let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            zip.start_file("M/manifest.json", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(manifest("m", version).as_bytes()).unwrap();
            zip.finish().unwrap();
            path
        };
        let first = install_file(&mods_dir, &archive("1.0"));
        assert!(first.error.is_none() && first.replaced.is_empty());
        assert_eq!(first.added, ["m"]);
        let second = install_file(&mods_dir, &archive("2.0"));
        assert!(second.added.is_empty());
        let keys: Vec<String> = second.replaced.into_iter().map(|(_, key)| key).collect();
        restore(&mods_dir, &keys).unwrap();
        assert_eq!(mods::scan(&mods_dir).unwrap()[0].version, "1.0");
        let missing = install_file(&mods_dir, &dir.path().join("none.zip")).error.unwrap();
        assert_eq!(missing.code, "io");
        assert!(missing.detail.starts_with("none.zip: "));
        let text = install_file(&mods_dir, Path::new("notes.txt")).error.unwrap();
        assert_eq!((text.code, &*text.detail), ("unsupported_archive", "notes.txt"));
    }

    #[test]
    fn enables_a_disabled_dependency() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".Group/M")).unwrap();
        fs::write(dir.path().join(".Group/M/manifest.json"), manifest("m", "1.0")).unwrap();
        enable(dir.path(), &["M".into()]).unwrap();
        assert!(mods::scan(dir.path()).unwrap()[0].enabled);
    }

    #[test]
    fn percent_reports_changes_only() {
        let seen = std::cell::RefCell::new(Vec::new());
        let report = percent(|p| seen.borrow_mut().push(p));
        for done in [0, 1, 2, 500, 1000] {
            report(done, 1000);
        }
        report(5, 0);
        drop(report);
        assert_eq!(seen.into_inner(), [0, 50, 100, 0]);
    }
}
