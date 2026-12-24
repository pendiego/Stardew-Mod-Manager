//! Renders one page to a PNG with sample data, the way the app draws it.
//!
//! `cargo run --profile dev-fast --example snapshot -- <page> <out.png> [--size 1280x800] [--scale 1.25] [--lang pt] [--free-art] [--at 60] [--busy] [--bench]`
//!
//! `--at` is the milliseconds since the page opened; without it every animation is over.
//! `--busy` shows the loading states.

use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use slint::{
    ComponentHandle, Image, LogicalSize, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel,
    platform::{
        Platform, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};
use stardew_mod_manager::*;

struct Headless(Rc<MinimalSoftwareWindow>, Rc<Cell<Duration>>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.1.get()
    }
}

struct Args {
    page: String,
    out: PathBuf,
    size: (f32, f32),
    scale: f32,
    lang: String,
    game_art: bool,
    at: Duration,
    busy: bool,
    bench: bool,
}

fn args() -> Option<Args> {
    let mut args = std::env::args().skip(1);
    let (page, out) = (args.next()?, args.next()?.into());
    let at = Duration::from_secs(10);
    let mut a = Args { page, out, size: (1280., 800.), scale: 1., lang: "en".into(), game_art: true, at, busy: false, bench: false };
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--size" => {
                let size = args.next()?;
                let (w, h) = size.split_once('x')?;
                a.size = (w.parse().ok()?, h.parse().ok()?);
            }
            "--scale" => a.scale = args.next()?.parse().ok()?,
            "--lang" => a.lang = args.next()?,
            "--free-art" => a.game_art = false,
            "--at" => a.at = Duration::from_millis(args.next()?.parse().ok()?),
            "--bench" => a.bench = true,
            "--busy" => a.busy = true,
            _ => return None,
        }
    }
    Some(a)
}

/// A checked pattern at the thumbnail's physical size, so uneven scaling would show.
fn thumb(scale: f32, tint: [u8; 3]) -> Image {
    let (w, h) = ((112. * scale).round() as u32, (72. * scale).round() as u32);
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let [r, g, b] = if (x / 8 + y / 8) % 2 == 0 { tint } else { tint.map(|c| c / 2) };
        *pixel = Rgba8Pixel { r, g, b, a: 255 };
    }
    Image::from_rgba8(buffer)
}

/// A piece of the free art on a field. The README shows these pages, so no mod's own picture.
fn scene(scale: f32, piece: &str, sky: [u8; 3]) -> Image {
    let ui = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/");
    let art = image::open(format!("{ui}{piece}.png")).unwrap().into_rgba8();
    let density = if piece == "icon" { 16 } else { 12 };
    let (cols, rows) = (art.width() / density, art.height() / density);
    let (left, top) = ((28 - cols) / 2, 17 - rows);
    let (w, h) = ((112. * scale).round() as u32, (72. * scale).round() as u32);
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w * 28 / w, i as u32 / w * 18 / h);
        let drawn = (x.wrapping_sub(left) < cols && y.wrapping_sub(top) < rows)
            .then(|| art.get_pixel((x - left) * density + density / 2, (y - top) * density + density / 2).0)
            .filter(|color| color[3] > 127);
        let [r, g, b] = match (drawn, y) {
            (Some([r, g, b, _]), _) => [r, g, b],
            (None, 0..13) => sky,
            (None, 13) => [0xa5, 0xc9, 0x4d],
            (None, _) => [0x7d, 0xa8, 0x3a],
        };
        *pixel = Rgba8Pixel { r, g, b, a: 255 };
    }
    Image::from_rgba8(buffer)
}

fn rows(args: &Args) -> ModelRc<ModRow> {
    let scenes = [
        ("art/settings", [0x8f, 0xd3, 0xe8]),
        ("icon", [0xf7, 0xc6, 0x8a]),
        ("art/search", [0xc3, 0xb1, 0xe1]),
        ("art/backpack", [0x8f, 0xd3, 0xe8]),
        ("art/mail", [0xf4, 0xb6, 0xc2]),
    ];
    let sample = [
        ("Content Patcher", "Loads content packs that change the game's data, images, and maps without replacing the original files.", "Pathoschild", 25_400_000, "Modding Tools", InstallState::Nexus),
        ("Farm Type Manager (FTM)", "Farm Type Manager (FTM) is a framework that lets other mods spawn objects, forage and monsters.", "Esca-MMC", 11_500_000, "Modding Tools", InstallState::Installed),
        ("StardewHack", "Library mod used by my other mods. Doesn't do much on its own.", "bcmpinc", 5_100_000, "Modding Tools", InstallState::Install),
        ("Fashion Sense", "Framework which allows for bigger accessories, hairstyles, hats, shirts, pants and sleeves.", "PeacefulEnd", 4_300_000, "Modding Tools", InstallState::Update),
        ("Custom Companions", "Framework for creating custom entities that can be spawned on maps or follow the player.", "PeacefulEnd", 4_200_000, "Modding Tools", InstallState::Downloading),
        ("Machine Control Panel", "Shows and edits machine rules.", "mushymato", 87_300, "User Interface", InstallState::Incompatible),
        ("A mod that is on GitHub only and has a really long name that cannot fit in the row", "", "someone", 0, "", InstallState::Enable),
        ("Font Smasher", "Replaces fonts.", "ichortower", 950, "Visuals and Graphics", InstallState::Waiting),
        ("Queued mod", "Waits for its turn.", "nobody", 1_200, "Items", InstallState::Queued),
    ];
    let rows = sample.into_iter().enumerate().map(|(i, (name, summary, author, downloads, category, state))| ModRow {
        id: name.into(),
        name: name.into(),
        summary: summary.into(),
        author: author.into(),
        downloads,
        category: category.into(),
        both: matches!(i, 1 | 2 | 6),
        thumb: match (args.game_art, i % 3) {
            (false, _) => scene(args.scale, scenes[i % 5].0, scenes[i % 5].1),
            (true, 2) => Image::default(),
            (true, _) => thumb(args.scale, [90, 60 + 20 * i as u8, 140]),
        },
        state,
        progress: 42,
    });
    ModelRc::new(VecModel::from_iter(rows))
}

fn model<T: Clone + 'static>(rows: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(rows))
}

const GAME: &str = "D:\\SteamLibrary\\steamapps\\common\\Stardew Valley";

fn fill(ui: &AppWindow, args: &Args) {
    let hub = ui.global::<Hub>();
    let toast = |id, kind, code: &str, detail: &str, undo| Toast { id, kind, code: code.into(), detail: detail.into(), count: 1, undo };
    hub.set_searching(args.busy);
    hub.set_steam_busy(args.busy);
    hub.set_restart_pending(args.busy);
    ui.global::<ExploreState>().set_loading(args.busy);
    ui.global::<UpdatesState>().set_checking(args.busy);
    ui.global::<SettingsState>().set_refreshing(args.busy);
    ui.global::<SettingsState>().set_clearing_backups(args.busy);
    ui.global::<DetailState>().set_loading(args.busy);
    ui.global::<DetailState>().set_picture_loading(args.busy);
    let (page, dialog) = match args.page.as_str() {
        "explore" => (Page::Explore, Dialog::None),
        "offline" => {
            ui.global::<ExploreState>().set_failed(true);
            (Page::Explore, Dialog::None)
        }
        "installed" => (Page::Installed, Dialog::None),
        "updates" => (Page::Updates, Dialog::None),
        "settings" | "settings-prefs" | "settings-storage" | "settings-about" | "settings-about-downloading"
        | "settings-about-ready" | "settings-about-failed" => {
            let section = ["settings", "settings-prefs", "settings-storage"];
            let section = section.iter().position(|s| *s == args.page).unwrap_or(3);
            ui.global::<SettingsState>().set_section(section as i32);
            hub.set_update(match args.page.strip_prefix("settings-about-") {
                Some("downloading") => AppUpdate::Downloading,
                Some("ready") => AppUpdate::Ready,
                Some("failed") => AppUpdate::Failed,
                _ if args.busy => AppUpdate::Checking,
                _ => AppUpdate::Idle,
            });
            hub.set_update_version("0.2.0".into());
            hub.set_update_progress(42);
            (Page::Settings, Dialog::None)
        }
        "detail" | "detail-both" => (Page::Explore, Dialog::Detail),
        "plan" => (Page::Explore, Dialog::Plan),
        "waiting" => (Page::Explore, Dialog::Waiting),
        "steam" => (Page::Explore, Dialog::Steam),
        "drop" => {
            hub.set_dropping(true);
            (Page::Explore, Dialog::None)
        }
        "steam-pending" => (Page::Installed, Dialog::None),
        "update-toast" => {
            hub.set_toasts(model([toast(0, ToastKind::AppUpdate, "", "0.2.0", false)]));
            (Page::Explore, Dialog::None)
        }
        "setup-welcome" | "setup-game" | "setup-search" | "setup-smapi" | "setup-ready" => {
            hub.set_setup(true);
            hub.set_searching(args.page == "setup-search");
            let setup = ui.global::<SetupState>();
            setup.set_step(match args.page.as_str() {
                "setup-welcome" => 0,
                "setup-smapi" => 2,
                "setup-ready" => 3,
                _ => 1,
            });
            if args.page != "setup-search" {
                setup.set_copies(model([GAME.into(), "C:\\Games\\Stardew Valley".into()]));
            }
            (Page::Explore, Dialog::None)
        }
        // Nothing installed, no SMAPI, Nexus down.
        "empty" => {
            hub.set_smapi_installed(false);
            ui.global::<ExploreState>().set_failed(true);
            return;
        }
        "empty-installed" => {
            hub.set_smapi_installed(false);
            hub.set_page(Page::Installed);
            return;
        }
        other => {
            eprintln!("unknown page {other}");
            std::process::exit(2);
        }
    };
    hub.set_page(page);
    hub.set_dialog(dialog);
    let pending = args.page.starts_with("steam") || args.page == "settings";
    hub.set_steam(if pending { SteamStatus::Pending } else { SteamStatus::Done });
    ui.global::<ExploreState>().set_rows(rows(args));

    let installed = |name: &str, author: &str, content_pack, enabled, problem: &str, missing: &str| InstalledRow {
        name: name.into(),
        author: author.into(),
        version: "2.9.1".into(),
        content_pack,
        enabled,
        problem: problem.into(),
        missing: missing.into(),
        busy: args.busy && matches!(name, "Machine Control Panel" | "Old portraits"),
    };
    let state = ui.global::<InstalledState>();
    state.set_rows(model([
        installed("Font Smasher", "ichortower", false, true, "missing", "Content Patcher, Generic Mod Config Menu"),
        installed("Machine Control Panel", "mushymato", false, true, "", ""),
        installed("Seasonal Outfits - Slightly Cuter Aesthetic", "Poltergeister", true, false, "", ""),
        installed("Old portraits", "", false, true, "xnb_mod", ""),
        installed("StardewUI", "focustense", false, true, "", ""),
        installed("Tractor Mod", "Pathoschild", false, true, "", ""),
    ]));
    state.set_total(6);
    state.set_active(4);
    state.set_problems(2);

    let update = |name: &str, source: &str, state| UpdateRow {
        name: name.into(),
        old: "1.4.0".into(),
        new: "1.5.2".into(),
        source: source.into(),
        state,
        progress: 42,
    };
    ui.global::<UpdatesState>().set_rows(model([
        update("SMAPI", "GitHub", InstallState::Update),
        update("Machine Control Panel", "GitHub", InstallState::Downloading),
        update("Content Patcher", "Nexus", InstallState::Waiting),
    ]));
    if page == Page::Updates {
        hub.set_toasts(model([
            toast(0, ToastKind::Error, "game_running", "Acesso negado. (os error 5)", false),
            toast(1, ToastKind::Updated, "", "Generic Mod Config Menu", true),
        ]));
    }
    hub.set_update_count(3);

    let settings = ui.global::<SettingsState>();
    settings.set_game_dir(if args.page == "setup-search" { "" } else { GAME }.into());
    settings.set_downloads_dir("C:\\Users\\farmer\\Downloads".into());
    settings.set_smapi_version(if args.page == "setup-smapi" { "" } else { "4.5.1" }.into());
    settings.set_smapi_latest("4.5.2".into());
    settings.set_launch_options(format!("\"{GAME}\\StardewModdingAPI.exe\" %command%").into());
    settings.set_index_hours(75);
    settings.set_index_mods(4720);
    settings.set_cache_size(18_300);
    settings.set_backup_size(640);
    settings.set_app_version("0.1.0".into());

    let detail = ui.global::<DetailState>();
    detail.set_name("Farm Type Manager (FTM), under a name so long that it needs a second line".into());
    detail.set_author("Esca-MMC".into());
    detail.set_version("1.26.0".into());
    detail.set_note("use Something Else instead. This one has not been updated since 1.5.".into());
    detail.set_broke_in("Stardew Valley 1.6".into());
    detail.set_unofficial("1.26.1-unofficial.1".into());
    detail.set_requires("Content Patcher, StardewUI".into());
    detail.set_description("Lets other mods spawn objects, forage and monsters.\n\n- One line of the description\n- Another line\n".repeat(6).into());
    detail.set_has_nexus(true);
    detail.set_has_github(true);
    detail.set_state(InstallState::Incompatible);
    if args.page == "detail-both" {
        detail.set_note("".into());
        detail.set_broke_in("".into());
        detail.set_unofficial("".into());
        detail.set_both(true);
        detail.set_github_version("1.26.0".into());
        detail.set_nexus_version("1.27.0".into());
        detail.set_nexus_newer(true);
        detail.set_state(InstallState::Install);
    }

    let row = |kind, name: &str, size, state| PlanRow { kind, name: name.into(), size, state };
    let plan = ui.global::<PlanState>();
    plan.set_rows(model([
        row(PlanKind::Github, "StardewUI", 1_340, InstallState::Install),
        row(PlanKind::Github, "Machine Control Panel", 130, InstallState::Install),
        row(PlanKind::Enable, "SpaceCore", 0, InstallState::Enable),
        row(PlanKind::Nexus, "Content Patcher", 0, InstallState::Nexus),
        row(PlanKind::Nexus, "Generic Mod Config Menu", 0, InstallState::Waiting),
        row(PlanKind::Unknown, "someone.UnknownFramework", 0, InstallState::Install),
    ]));
    plan.set_github(2);
    plan.set_enable(1);
    plan.set_nexus(2);
    ui.global::<WaitingState>().set_name("Farm Type Manager (FTM), under a name so long that it needs a second line".into());
}

fn set_language_and_art(art: &Art, args: &Args) {
    slint::select_bundled_translation(&args.lang).unwrap();
    if args.game_art {
        let dir = hub_core::game::known().into_iter().next().expect("Stardew Valley not found; use --free-art");
        let start = Instant::now();
        let pieces = art::load(&dir).unwrap();
        println!("art decoded in {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
        art::apply(art, pieces);
    }
}

fn main() {
    let Some(args) = args() else {
        eprintln!("usage: snapshot <page> <out.png> [--size 1280x800] [--scale 1.25] [--lang pt] [--free-art] [--at 60] [--busy] [--bench]");
        std::process::exit(2);
    };
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(Headless(window.clone(), clock.clone()))).unwrap();

    if args.page == "gallery" {
        let ui = Gallery::new().unwrap();
        set_language_and_art(&ui.global::<Art>(), &args);
        shoot(&ui, &args, &window, &clock);
    } else if let Some(page) = args.page.strip_prefix("installer") {
        let ui = InstallerWindow::new().unwrap();
        set_language_and_art(&ui.global::<Art>(), &args);
        ui.set_step(if page.starts_with("-remove") { InstallerStep::Remove } else { InstallerStep::Install });
        ui.set_version("0.1.0".into());
        ui.set_installed(page == "-again");
        ui.set_desktop(true);
        ui.set_busy(args.busy);
        if page.ends_with("-error") {
            ui.set_error("app_running".into());
        }
        shoot(&ui, &args, &window, &clock);
    } else {
        let ui = AppWindow::new().unwrap();
        set_language_and_art(&ui.global::<Art>(), &args);
        fill(&ui, &args);
        shoot(&ui, &args, &window, &clock);
    }
}

fn shoot(ui: &impl ComponentHandle, args: &Args, window: &MinimalSoftwareWindow, clock: &Cell<Duration>) {
    ui.window().dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: args.scale });
    ui.window().set_size(LogicalSize::new(args.size.0, args.size.1));
    ui.show().unwrap();

    let size = ui.window().size();
    let mut frame = vec![PremultipliedRgbaColor::default(); (size.width * size.height) as usize];
    let mut render = || {
        slint::platform::update_timers_and_animations();
        ui.window().request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut frame, size.width as usize);
        });
    };
    // Animations start here.
    render();
    clock.set(args.at);
    // A list settles its row heights and scrollbar after the first pass.
    (0..3).for_each(|_| render());
    if args.bench {
        const FRAMES: u32 = 100;
        let start = Instant::now();
        (0..FRAMES).for_each(|_| render());
        println!("{:.2} ms per full repaint at {}x{}", start.elapsed().as_secs_f64() * 1e3 / FRAMES as f64, size.width, size.height);
    }

    let bytes: Vec<u8> = frame.iter().flat_map(|p| [p.red, p.green, p.blue, p.alpha]).collect();
    image::save_buffer(&args.out, &bytes, size.width, size.height, image::ColorType::Rgba8).unwrap();
}
