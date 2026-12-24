slint::include_modules!();

pub mod art;

use slint::ComponentHandle;

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Without the game or with unreadable textures the interface keeps its plain style.
        let Some(Ok(pieces)) = hub_core::game::find().map(|dir| art::load(&dir)) else { return };
        let _ = weak.upgrade_in_event_loop(move |ui| art::apply(&ui.global::<Art>(), pieces));
    });
    ui.run()
}
