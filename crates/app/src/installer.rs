//! Installs the app for the current user and removes it. Each release has the same exe under two
//! names. With "setup" in its name, as in `Stardew-Mod-Manager-Setup.exe`, it opens the installer.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{self, Command},
    thread,
};

use hub_core::{Error, Result, update};
use slint::{CloseRequestResponse, ComponentHandle};
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile},
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface},
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
};

use crate::{
    InstallerStep, InstallerWindow, running,
    settings::{Dirs, Settings},
};

const NAME: &str = "Stardew Mod Manager";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
struct Places {
    dir: PathBuf,
    start_menu: PathBuf,
    /// `None` when Windows cannot reach it, for example on an unplugged drive.
    desktop: Option<PathBuf>,
    /// On the drive of `dir`, because a running exe cannot move to another one. `%TEMP%` can be elsewhere.
    temp: PathBuf,
    /// Below `HKEY_CURRENT_USER`; Windows lists the app from it.
    key: String,
}

impl Places {
    fn find() -> Option<Self> {
        let link = format!("{NAME}.lnk");
        let local = dirs::data_local_dir()?;
        Some(Self {
            dir: local.join(r"Programs\StardewModManager"),
            start_menu: dirs::config_dir()?.join(r"Microsoft\Windows\Start Menu\Programs").join(&link),
            desktop: dirs::desktop_dir().map(|dir| dir.join(link)),
            temp: local.join("Temp"),
            key: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\StardewModManager".into(),
        })
    }

    fn exe(&self) -> PathBuf {
        self.dir.join("stardew-mod-manager.exe")
    }
}

fn install(source: &Path, places: &Places, desktop: bool) -> Result<()> {
    let exe = places.exe();
    fs::create_dir_all(&places.dir)?;
    let updates = exe.exists();
    update::place(source, &exe)?;
    register(places, &exe, desktop).inspect_err(|_| {
        if updates {
            let _ = update::undo(&exe);
        } else {
            let _ = fs::remove_file(&exe);
            let _ = fs::remove_dir(&places.dir);
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&places.key);
        }
    })
}

/// Lists the app in Windows and creates its shortcuts.
fn register(places: &Places, exe: &Path, desktop: bool) -> Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&places.key)?;
    for (name, value) in [
        ("DisplayName", NAME.to_owned()),
        ("DisplayVersion", VERSION.to_owned()),
        ("DisplayIcon", exe.display().to_string()),
        ("Publisher", "pendiego".to_owned()),
        ("InstallLocation", places.dir.display().to_string()),
        ("UninstallString", format!("\"{}\" --uninstall", exe.display())),
    ] {
        key.set_value(name, &value)?;
    }
    let kilobytes = (fs::metadata(exe)?.len() / 1024) as u32;
    for (name, value) in [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", kilobytes)] {
        key.set_value(name, &value)?;
    }
    shortcut(&places.start_menu, exe)?;
    if let Some(link) = &places.desktop {
        // Windows can protect the desktop from new programs. The app works without this shortcut.
        let _ = if desktop { shortcut(link, exe) } else { missing_ok(fs::remove_file(link)) };
    }
    Ok(())
}

fn shortcut(link: &Path, exe: &Path) -> Result<()> {
    // SAFETY: plain COM calls; the strings live until each call returns.
    let saved = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER).and_then(|shell| {
            shell.SetPath(&HSTRING::from(exe))?;
            shell.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
        })
    };
    saved.map_err(|e| Error::new("io", e.message()))
}

/// Leaves the mods, SMAPI and the backups in the game's folder.
fn remove(places: &Places, dirs: &Dirs, settings: bool) -> Result<()> {
    let exe = places.exe();
    if exe.exists() {
        // First, because nothing else has changed if it fails.
        // shortcut: a running exe can be moved but not deleted, so it stays in the temporary folder
        // until Windows cleans that up. Delete it from a second process if someone minds the space.
        fs::create_dir_all(&places.temp)?;
        let moved = places.temp.join(format!("stardew-mod-manager-{}.exe", process::id()));
        fs::rename(&exe, &moved)?;
        let _ = fs::remove_file(moved);
    }
    update::clean(&exe);
    let _ = fs::remove_dir(&places.dir);
    for link in [Some(&places.start_menu), places.desktop.as_ref()].into_iter().flatten() {
        let _ = fs::remove_file(link);
    }
    let _ = fs::remove_dir_all(&dirs.cache);
    missing_ok(RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&places.key))?;
    if settings {
        for name in ["settings.json", "settings.json.tmp", "lock"] {
            missing_ok(fs::remove_file(dirs.config.join(name)))?;
        }
        let _ = fs::remove_dir(&dirs.config);
    }
    Ok(())
}

fn missing_ok(result: io::Result<()>) -> Result<()> {
    match result {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// An update replaces only the exe, so each start of the installed app writes its version for the
/// list of apps in Windows.
pub fn note_version(exe: &Path) {
    if let Some(places) = Places::find().filter(|places| places.exe() == exe)
        && let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(places.key, KEY_SET_VALUE)
    {
        let _ = key.set_value("DisplayVersion", &VERSION);
    }
}

/// What to show instead of the app.
pub fn step(exe: &Path) -> Option<InstallerStep> {
    if env::args_os().nth(1).is_some_and(|arg| arg == "--uninstall") {
        return Some(InstallerStep::Remove);
    }
    let name = exe.file_name()?.to_string_lossy().to_lowercase();
    name.contains("setup").then_some(InstallerStep::Install)
}

pub fn run(step: InstallerStep, source: PathBuf, dirs: Dirs) -> std::result::Result<(), slint::PlatformError> {
    let places = Places::find().ok_or("Windows did not say where the user's folders are")?;
    let ui = InstallerWindow::new()?;
    if let Some(lang) = Settings::load(&dirs.config).lang {
        let _ = slint::select_bundled_translation(&lang);
    }
    let installed = places.exe().exists();
    ui.set_step(step);
    ui.set_version(VERSION.into());
    ui.set_installed(installed);
    ui.set_desktop(!installed || places.desktop.as_ref().is_some_and(|link| link.exists()));
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        // Closing the window now would end the process with the work half done.
        let busy = weak.upgrade().is_some_and(|ui| ui.get_busy());
        if busy { CloseRequestResponse::KeepWindowShown } else { CloseRequestResponse::HideWindow }
    });
    let weak = ui.as_weak();
    ui.on_go(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_busy(true);
        ui.set_error("".into());
        let (weak, source, places, dirs) = (weak.clone(), source.clone(), places.clone(), dirs.clone());
        let (step, desktop, settings) = (ui.get_step(), ui.get_desktop(), ui.get_remove_settings());
        thread::spawn(move || {
            let result = work(step, &source, &places, &dirs, desktop, settings);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_busy(false);
                match result {
                    Ok(()) if step == InstallerStep::Remove => ui.set_step(InstallerStep::Removed),
                    Ok(()) => {
                        let _ = ui.hide();
                    }
                    Err(e) => {
                        ui.set_detail(e.detail.into());
                        ui.set_error(e.code.into());
                    }
                }
            });
        });
    });
    ui.run()
}

fn work(step: InstallerStep, source: &Path, places: &Places, dirs: &Dirs, desktop: bool, settings: bool) -> Result<()> {
    if running(dirs) {
        return Err(Error::new("app_running", ""));
    }
    if step == InstallerStep::Remove {
        return remove(places, dirs, settings).map_err(|e| Error::new("app_remove", e.detail));
    }
    install(source, places, desktop)
        .and_then(|()| Ok(Command::new(places.exe()).current_dir(&places.dir).spawn()?))
        .map_err(|e| Error::new("app_install", e.detail))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_over_an_older_copy_and_removes_only_its_own_files() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        let key = format!(r"Software\stardew-mod-manager-test-{}", process::id());
        let desktop = at("desktop.lnk");
        let places = Places {
            dir: at("app"),
            start_menu: at("menu.lnk"),
            desktop: Some(desktop.clone()),
            temp: at("temp"),
            key: key.clone(),
        };
        let dirs = Dirs { config: at("config"), cache: at("cache") };
        let registry = RegKey::predef(HKEY_CURRENT_USER);
        for dir in [&dirs.config, &dirs.cache] {
            fs::create_dir(dir).unwrap();
        }
        let source = at("Setup.exe");

        fs::write(&source, "one").unwrap();
        install(&source, &places, false).unwrap();
        assert!(places.start_menu.exists() && !desktop.exists());
        fs::write(&source, "two").unwrap();
        install(&source, &places, true).unwrap();
        assert_eq!(fs::read_to_string(places.exe()).unwrap(), "two");
        let link = fs::read(&desktop).unwrap();
        assert!(link.windows(23).any(|part| part == b"stardew-mod-manager.exe"), "the shortcut opens the app");
        let listed: String = registry.open_subkey(&key).unwrap().get_value("UninstallString").unwrap();
        assert_eq!(listed, format!("\"{}\" --uninstall", places.exe().display()));

        install(&source, &places, false).unwrap();
        assert!(!desktop.exists(), "no longer wanted");

        for mine in ["app/mine.txt", "config/mine.txt", "config/settings.json"] {
            fs::write(at(mine), "").unwrap();
        }
        remove(&places, &dirs, false).unwrap();
        assert!(!places.exe().exists() && !places.start_menu.exists());
        assert!(registry.open_subkey(&key).is_err());
        assert!(at("app/mine.txt").exists() && at("config/settings.json").exists() && !dirs.cache.exists());

        remove(&places, &dirs, true).unwrap();
        assert!(at("config/mine.txt").exists() && !at("config/settings.json").exists());
    }

    #[test]
    fn a_failed_install_leaves_things_as_they_were() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        // Longer than the 255 characters Windows allows, so it is refused and nothing is written.
        let key = "x".repeat(300);
        let places = Places { dir: at("app"), start_menu: at("menu.lnk"), desktop: None, temp: at("temp"), key };
        let source = at("Setup.exe");
        fs::write(&source, "new").unwrap();

        assert!(install(&source, &places, false).is_err());
        assert!(!places.dir.exists());

        fs::create_dir(&places.dir).unwrap();
        fs::write(places.exe(), "old").unwrap();
        for _ in 0..2 {
            assert!(install(&source, &places, false).is_err());
            assert_eq!(fs::read_to_string(places.exe()).unwrap(), "old");
            assert_eq!(fs::read_dir(&places.dir).unwrap().count(), 1);
        }
    }
}
