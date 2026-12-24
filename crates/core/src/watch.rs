//! Assisted Nexus download: waits for the file to land in Downloads.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{Error, Result};

const EXPIRY: Duration = Duration::from_secs(30 * 60);

/// The page the user downloads from. `file_id` from `nexus::main_file`.
pub fn page_url(nexus_id: u32, file_id: Option<u64>) -> String {
    let page = format!("https://www.nexusmods.com/stardewvalley/mods/{nexus_id}?tab=files");
    match file_id {
        Some(file) => format!("{page}&file_id={file}"),
        None => page,
    }
}

#[derive(Debug, Default)]
pub struct Watcher {
    pending: HashMap<u32, Pending>,
}

#[derive(Debug)]
struct Pending {
    existing: HashSet<OsString>,
    /// Size of each candidate at the previous poll.
    sizes: HashMap<OsString, u64>,
    expires: Instant,
}

impl Watcher {
    /// Remembers what is already in `downloads`. `downloads_dir_missing` if it is not a folder.
    pub fn add(&mut self, nexus_id: u32, downloads: &Path, now: Instant) -> Result<()> {
        if !downloads.is_dir() {
            return Err(Error::new("downloads_dir_missing", downloads.display().to_string()));
        }
        let expires = now + EXPIRY;
        // Asking again keeps the first snapshot: the file may already be arriving.
        if let Some(pending) = self.pending.get_mut(&nexus_id) {
            pending.expires = expires;
            return Ok(());
        }
        let existing = fs::read_dir(downloads)?.flatten().map(|e| e.file_name()).collect();
        self.pending.insert(nexus_id, Pending { existing, sizes: HashMap::new(), expires });
        Ok(())
    }

    pub fn cancel(&mut self, nexus_id: u32) {
        self.pending.remove(&nexus_id);
    }

    /// Nothing pending: the caller stops polling.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Call once per second. Matched and expired entries leave the pending list.
    pub fn poll(&mut self, downloads: &Path, now: Instant) -> Poll {
        let mut poll = Poll::default();
        let names: Vec<OsString> =
            fs::read_dir(downloads).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
        self.pending.retain(|&id, pending| {
            let tag = format!("-{id}-");
            for name in &names {
                if pending.existing.contains(name) || !is_archive_of(name.as_ref(), &tag) {
                    continue;
                }
                let path = downloads.join(name);
                // Not the directory entry's size: Windows updates it late for files being written.
                let Ok(size) = fs::metadata(&path).map(|m| m.len()) else { continue };
                // Firefox keeps an empty placeholder while its `.part` grows.
                if pending.sizes.insert(name.clone(), size) == Some(size) && size > 0 {
                    poll.ready.push((id, path));
                    return false;
                }
            }
            if now >= pending.expires {
                poll.expired.push(id);
                return false;
            }
            true
        });
        poll
    }
}

fn is_archive_of(name: &Path, tag: &str) -> bool {
    let archive = name
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["zip", "7z", "rar"].iter().any(|a| e.eq_ignore_ascii_case(a)));
    archive && name.to_string_lossy().contains(tag)
}

#[derive(Debug, Default)]
pub struct Poll {
    pub ready: Vec<(u32, PathBuf)>,
    pub expired: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_finished_archive_of_the_mod_matches() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
        write("Old-1915-1-0-1.zip", "old");
        let now = Instant::now();
        let mut watcher = Watcher::default();
        watcher.add(1915, dir.path(), now).unwrap();

        write("Other-2400-4-5-1.zip", "x");
        write("Content Patcher-1915-2-9-1.zip.crdownload", "x");
        write("Empty-1915-2-9-1.zip", "");
        write("Content Patcher 2.9.1-1915-2-9-1-1773542770.zip", "a");
        assert!(watcher.poll(dir.path(), now).ready.is_empty());
        write("Content Patcher 2.9.1-1915-2-9-1-1773542770.zip", "ab");
        assert!(watcher.poll(dir.path(), now).ready.is_empty(), "still growing");

        let ready = watcher.poll(dir.path(), now).ready;
        let path = dir.path().join("Content Patcher 2.9.1-1915-2-9-1-1773542770.zip");
        assert_eq!(ready, [(1915, path)]);
        assert!(watcher.is_empty());
    }

    #[test]
    fn entries_expire_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut watcher = Watcher::default();
        watcher.add(1, dir.path(), now).unwrap();
        watcher.add(2, dir.path(), now).unwrap();
        watcher.cancel(2);
        assert!(watcher.poll(dir.path(), now + EXPIRY - Duration::from_secs(1)).expired.is_empty());
        assert_eq!(watcher.poll(dir.path(), now + EXPIRY).expired, [1]);
        assert!(watcher.is_empty());
        let missing = watcher.add(1, &dir.path().join("none"), now).unwrap_err();
        assert_eq!(missing.code, "downloads_dir_missing");
    }
}
