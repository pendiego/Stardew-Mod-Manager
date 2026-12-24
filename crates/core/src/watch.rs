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

/// The page the user downloads from. Not the page of one file (`&file_id=`): signed-out visitors
/// get an empty tab there, without the link to log in.
pub fn page_url(nexus_id: u32) -> String {
    format!("https://www.nexusmods.com/stardewvalley/mods/{nexus_id}?tab=files")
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
            for name in &names {
                if pending.existing.contains(name) || !is_archive_of(name.as_ref(), id) {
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

pub fn is_archive(file: &Path) -> bool {
    file.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["zip", "7z", "rar"].iter().any(|a| e.eq_ignore_ascii_case(a)))
}

/// Nexus names its files `<name> <page> <version> <2026-12-07T10-28Z> <token>` since mid-2026, and
/// `<name>-<page>-<version>-<time>` before. Files from June 2026 may lack the page.
pub fn is_archive_of(file: &Path, nexus_id: u32) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let words: Vec<&str> = name.split(' ').collect();
    let is_time = |w: &&str| w.len() == 17 && w.ends_with('Z') && w.as_bytes()[10] == b'T';
    is_archive(file)
        && match words.iter().rposition(is_time) {
            Some(time) => time >= 2 && words[time - 2] == nexus_id.to_string(),
            None => name.contains(&format!("-{nexus_id}-")),
        }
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
    fn the_page_is_read_from_the_file_name_only() {
        let file = Path::new("C:/mods-2400-old/Content Patcher-1915-2-9-1.ZIP");
        assert!(is_archive_of(file, 1915));
        assert!(!is_archive_of(file, 191));
        assert!(!is_archive_of(file, 2400));
        assert!(!is_archive_of(&file.with_extension("zip.crdownload"), 1915));
        let new = Path::new("Split Wallets 3318 1.1.2 2026-12-07T10-28Z 60MtMinZh (1).zip");
        assert!(is_archive_of(new, 3318));
        assert!(!is_archive_of(new, 331));
        assert!(!is_archive_of(new, 12), "the month");
        let numbers = Path::new("100 Items 34179 2 2026-07-24T11-59Z kATsMWuTj-1-0-3.rar");
        assert!(is_archive_of(numbers, 34179));
        assert!([100, 2, 7, 1].iter().all(|page| !is_archive_of(numbers, *page)));
        assert!(!is_archive_of(Path::new("2.0 2026-07-24T11-59Z a.zip"), 2));
        assert!(!is_archive_of(Path::new("Split Wallets_1.1.2_60MtMinZh.zip"), 3318));
    }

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
