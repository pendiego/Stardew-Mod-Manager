slint::include_modules!();

pub mod art;
mod catalog;
mod ops;
mod presence;
mod settings;
mod sound;
mod state;
mod thumbs;

use std::{fs::File, process::Command};

use hub_core::update;
use slint::ComponentHandle;

pub(crate) static INDEX: &[u8] = include_bytes!("../../../index/index.json");

pub fn run() -> Result<(), slint::PlatformError> {
    let exe = std::env::current_exe().ok();
    let dirs = settings::Dirs::find();
    let _ = std::fs::create_dir_all(&dirs.config);
    let lock = File::options().create(true).write(true).truncate(false).open(dirs.config.join("lock"));
    // Two instances would write to the same mods folder, and each deletes what it takes for the
    // leftovers of an interrupted install.
    if lock.as_ref().is_ok_and(|l| matches!(l.try_lock(), Err(std::fs::TryLockError::WouldBlock))) {
        show_running_instance();
        return Ok(());
    }
    let ui = AppWindow::new()?;
    state::start(&ui, dirs, exe.clone());
    ui.run()?;
    update::block_swaps();
    if let (true, Some(exe)) = (state::restarting(), exe) {
        // Held any longer, it would send the new instance away.
        drop(lock);
        // The new version may not start, for example because an antivirus took it.
        if Command::new(&exe).spawn().is_err() && update::undo(&exe).is_ok() {
            let _ = Command::new(exe).spawn();
        }
    }
    Ok(())
}

#[cfg(windows)]
fn show_running_instance() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut std::ffi::c_void;
        fn ShowWindow(window: *mut std::ffi::c_void, command: i32) -> i32;
        fn SetForegroundWindow(window: *mut std::ffi::c_void) -> i32;
    }
    const SW_RESTORE: i32 = 9;
    let title: Vec<u16> = "Stardew Mod Manager\0".encode_utf16().collect();
    // SAFETY: `title` is NUL-terminated, and the handle is used only when it is not null.
    unsafe {
        let window = FindWindowW(std::ptr::null(), title.as_ptr());
        if !window.is_null() {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
    }
}

#[cfg(not(windows))]
fn show_running_instance() {}
