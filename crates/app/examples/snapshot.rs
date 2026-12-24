//! Renders one page to a PNG with sample data, the way the app draws it.
//!
//! `cargo run --release --example snapshot -- <page> <out.png> [--size 1280x800] [--scale 1.25] [--lang pt] [--no-art] [--bench]`

use std::{path::PathBuf, rc::Rc, time::Instant};

use slint::{
    ComponentHandle, Image, LogicalSize, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel,
    platform::{
        Platform, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};
use stardew_mod_hub::{AppWindow, Art, ExploreState, InstallState, ModRow, Page, art};

struct Headless(Rc<MinimalSoftwareWindow>, Instant);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }

    fn duration_since_start(&self) -> std::time::Duration {
        self.1.elapsed()
    }
}

struct Args {
    page: String,
    out: PathBuf,
    size: (f32, f32),
    scale: f32,
    lang: String,
    art: bool,
    bench: bool,
}

fn args() -> Option<Args> {
    let mut args = std::env::args().skip(1);
    let (page, out) = (args.next()?, args.next()?.into());
    let mut a = Args { page, out, size: (1280., 800.), scale: 1., lang: "en".into(), art: true, bench: false };
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--size" => {
                let size = args.next()?;
                let (w, h) = size.split_once('x')?;
                a.size = (w.parse().ok()?, h.parse().ok()?);
            }
            "--scale" => a.scale = args.next()?.parse().ok()?,
            "--lang" => a.lang = args.next()?,
            "--no-art" => a.art = false,
            "--bench" => a.bench = true,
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

fn rows(scale: f32) -> ModelRc<ModRow> {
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
        thumb: if i % 3 == 2 { Image::default() } else { thumb(scale, [90, 60 + 20 * i as u8, 140]) },
        state,
        progress: 42,
    });
    ModelRc::new(VecModel::from_iter(rows))
}

fn main() {
    let Some(args) = args() else {
        eprintln!("usage: snapshot <page> <out.png> [--size 1280x800] [--scale 1.25] [--lang pt] [--no-art] [--bench]");
        std::process::exit(2);
    };
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless(window.clone(), Instant::now()))).unwrap();

    let ui = AppWindow::new().unwrap();
    slint::select_bundled_translation(&args.lang).unwrap();
    if args.art {
        let dir = hub_core::game::find().expect("Stardew Valley not found; use --no-art");
        let start = Instant::now();
        let pieces = art::load(&dir).unwrap();
        println!("art decoded in {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
        art::apply(&ui.global::<Art>(), pieces);
    }
    ui.set_page(match args.page.as_str() {
        "explore" => Page::Explore,
        "installed" => Page::Installed,
        "updates" => Page::Updates,
        "settings" => Page::Settings,
        // Not built yet: the empty window frame.
        "detail" | "plan" | "firstrun" => Page::Installed,
        other => {
            eprintln!("unknown page {other}");
            std::process::exit(2);
        }
    });
    ui.set_update_count(3);
    ui.global::<ExploreState>().set_rows(rows(args.scale));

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
