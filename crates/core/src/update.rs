//! Self-update from the latest GitHub release.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::{
    Error, Result,
    index::{Package, REPO},
    net, version,
};

/// Held while the exe has no file under its own name.
static SWAP: Mutex<()> = Mutex::new(());

/// The published package, only when it is newer than `current`.
pub fn check(current: &str) -> Result<Option<Package>> {
    let url = std::env::var("STARDEW_HUB_UPDATES")
        .unwrap_or_else(|_| format!("https://github.com/{REPO}/releases/latest/download/latest.json"));
    check_at(&url, current)
}

fn check_at(url: &str, current: &str) -> Result<Option<Package>> {
    match net::get_json::<Package>(url, &[]) {
        Ok(package) => Ok(version::newer(&package.version, current).then_some(package)),
        // Nothing published yet.
        Err(e) if e.code == "http" && e.detail == "404" => Ok(None),
        Err(e) => Err(e),
    }
}

/// Puts the package at `exe`, which may be running. On any error `exe` stays as it was.
pub fn install(package: &Package, exe: &Path, progress: &dyn Fn(u64, u64)) -> Result<()> {
    // `download` skips the size check for 0, and an unverified exe must never be installed.
    if package.size == 0 || package.sha256.is_empty() {
        return Err(Error::new("checksum", "the update has no size or SHA-256"));
    }
    let new = suffixed(exe, ".new");
    net::download(&package.url, &new, package.size, Some(&package.sha256), progress)
        .and_then(|()| swap(&new, exe))
        .map_err(|e| match e.code {
            // `From<io::Error>` calls a denied write a running game.
            "io" | "game_running" => Error::new("app_update", e.detail),
            _ => e,
        })
}

/// Copies `source` to `exe`, which may be running.
pub fn place(source: &Path, exe: &Path) -> Result<()> {
    let new = suffixed(exe, ".new");
    // `fs::copy` keeps the mark Windows puts on downloads, so its checks still cover the copy.
    if let Err(e) = fs::copy(source, &new) {
        let _ = fs::remove_file(new);
        return Err(e.into());
    }
    if exe.exists() { swap(&new, exe) } else { Ok(fs::rename(new, exe)?) }
}

/// Windows lets a running exe be renamed but not overwritten, so the old one stays as `.old`.
fn swap(new: &Path, exe: &Path) -> Result<()> {
    let _swapping = SWAP.lock();
    let old = suffixed(exe, ".old");
    let _ = fs::remove_file(&old);
    fs::rename(exe, &old)?;
    fs::rename(new, exe).map_err(|e| {
        let _ = fs::rename(&old, exe);
        e.into()
    })
}

/// Waits for a running swap and lets no other start. For the end of the process, which would
/// otherwise cut a swap in half and leave no exe.
pub fn block_swaps() {
    std::mem::forget(SWAP.lock());
}

/// Puts the version from before the update back.
pub fn undo(exe: &Path) -> Result<()> {
    Ok(fs::rename(suffixed(exe, ".old"), exe)?)
}

/// Removes what updates leave behind. Failures are ignored: the old process may still be exiting.
pub fn clean(exe: &Path) {
    for suffix in [".old", ".new", ".new.part"] {
        let _ = fs::remove_file(suffixed(exe, suffix));
    }
}

fn suffixed(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    use sha2::{Digest, Sha256};

    use super::*;

    fn app(dir: &Path) -> PathBuf {
        let exe = dir.join("stardew-mod-manager.exe");
        fs::write(&exe, "old").unwrap();
        exe
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn files(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    fn sha256(data: &str) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn serve(sha256: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = format!(r#"{{"version":"0.2.0","url":"{base}/app.exe","size":3,"sha256":"{sha256}"}}"#);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(&stream).lines().map(|l| l.unwrap());
                let request = lines.next().unwrap_or_default();
                lines.take_while(|l| !l.is_empty()).for_each(drop);
                let (status, body) = match request.split(' ').nth(1) {
                    Some("/latest.json") => ("200 OK", manifest.as_str()),
                    Some("/app.exe") => ("200 OK", "new"),
                    _ => ("404 Not Found", ""),
                };
                let length = body.len();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
                    .unwrap();
            }
        });
        base
    }

    #[test]
    fn swap_replaces_the_exe_and_keeps_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let exe = app(dir.path());
        fs::write(suffixed(&exe, ".new"), "new").unwrap();
        fs::write(suffixed(&exe, ".old"), "older").unwrap();
        swap(&suffixed(&exe, ".new"), &exe).unwrap();
        assert_eq!(read(&exe), "new");
        assert_eq!(read(&dir.path().join("stardew-mod-manager.exe.old")), "old");
        undo(&exe).unwrap();
        assert_eq!(read(&exe), "old");
    }

    #[cfg(windows)]
    #[test]
    fn place_keeps_the_mark_of_a_download() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, source) = (app(dir.path()), dir.path().join("Setup.exe"));
        fs::write(&source, "new").unwrap();
        let mark = "[ZoneTransfer]\r\nZoneId=3\r\n";
        fs::write(suffixed(&source, ":Zone.Identifier"), mark).unwrap();
        place(&source, &exe).unwrap();
        assert_eq!(read(&exe), "new");
        assert_eq!(read(&suffixed(&exe, ":Zone.Identifier")), mark);
    }

    #[test]
    fn swap_without_the_new_file_puts_the_exe_back() {
        let dir = tempfile::tempdir().unwrap();
        let exe = app(dir.path());
        assert!(swap(&suffixed(&exe, ".new"), &exe).is_err());
        assert_eq!(read(&exe), "old");
    }

    #[test]
    fn refuses_a_package_it_cannot_verify() {
        let dir = tempfile::tempdir().unwrap();
        let exe = app(dir.path());
        let url = format!("{}/app.exe", serve(""));
        for (size, sha256) in [(0, sha256("new")), (3, String::new())] {
            let package = Package { version: "0.2.0".into(), url: url.clone(), size, sha256 };
            assert_eq!(install(&package, &exe, &|_, _| {}).unwrap_err().code, "checksum");
            assert_eq!(read(&exe), "old");
        }
    }

    #[test]
    fn updates_from_a_published_release() {
        let dir = tempfile::tempdir().unwrap();
        let exe = app(dir.path());
        let url = format!("{}/latest.json", serve(&sha256("new")));
        assert!(check_at(&url, "0.2.0").unwrap().is_none());
        let package = check_at(&url, "0.1.0").unwrap().unwrap();
        install(&package, &exe, &|_, _| {}).unwrap();
        assert_eq!(read(&exe), "new");
        assert_eq!(read(&suffixed(&exe, ".old")), "old");
        clean(&exe);
        assert_eq!((read(&exe), files(dir.path())), ("new".to_owned(), 1));
    }

    #[test]
    fn nothing_published_is_not_an_error() {
        let url = format!("{}/missing.json", serve(""));
        assert!(check_at(&url, "0.1.0").unwrap().is_none());
    }

    #[test]
    fn a_failed_update_leaves_the_app_alone() {
        let dir = tempfile::tempdir().unwrap();
        let exe = app(dir.path());
        let failure = |sha256: &str| {
            let package = check_at(&format!("{}/latest.json", serve(sha256)), "0.1.0").unwrap().unwrap();
            install(&package, &exe, &|_, _| {}).unwrap_err().code
        };
        assert_eq!(failure(&sha256("other")), "checksum");
        assert_eq!((read(&exe), files(dir.path())), ("old".to_owned(), 1));

        // Stands in for a folder the app cannot write to.
        fs::create_dir(suffixed(&exe, ".new.part")).unwrap();
        assert_eq!(failure(&sha256("new")), "app_update");
        assert_eq!(read(&exe), "old");
    }
}
