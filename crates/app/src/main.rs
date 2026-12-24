#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> Result<(), slint::PlatformError> {
    // The software renderer samples nearest-neighbour, which pixel art needs.
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    stardew_mod_manager::run()
}
