//! Everything the interface shows, owned by the UI thread. Workers hand results back with `post`.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    Error, Result, game,
    index::Index,
    install::{self, InstallPlan},
    manifest::Dependency,
    mods::{self, InstalledMod},
    nexus::{self, NexusMod, Query, Sort},
    smapi::{self, Source, Update},
    steam::{self, Setup},
    update, version,
    watch::{self, Watcher},
};
use slint::{
    ComponentHandle, Image, Model, ModelRc, Timer, TimerMode, VecModel,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};

use crate::{
    AppUpdate, AppWindow, Art, Dialog, DetailState, ExploreState, Hub, INDEX, InstallState, InstalledRow,
    InstalledState, ModRow, Page, PlanKind, PlanRow, PlanState, SettingsState, SetupState, Sound, SteamStatus,
    Toast, ToastKind, Tr, UpdateRow, UpdatesState, WaitingState, art,
    catalog::{Catalog, Entry, SMAPI_PAGE},
    ops::{self, Outcome},
    presence::{self, Activity},
    settings::{Dirs, Settings},
    sound,
    thumbs::{self, Thumbs},
};

/// Key of the SMAPI installation for `game` in `State::jobs`; the others are download URLs.
fn smapi_job(game: &Path) -> String {
    format!("smapi {}", game.display())
}

const QUEUED: i32 = -1;

type Job = Box<dyn FnOnce() + Send>;

struct State {
    ui: slint::Weak<AppWindow>,
    dirs: Dirs,
    settings: Settings,
    game: Option<PathBuf>,
    game_version: String,
    /// Every copy of the game found or chosen, oldest first, so the list never moves under the user.
    copies: Vec<PathBuf>,
    searching: bool,
    smapi: Option<String>,
    installed: Vec<InstalledMod>,
    steam: Option<bool>,
    steam_busy: bool,

    catalog: Catalog,
    meta: HashMap<u32, NexusMod>,
    meta_failed: bool,
    refreshing: bool,

    entries: Vec<Entry>,
    /// Matches on Nexus; more than `entries` while there are pages left.
    total: usize,
    /// Answers to older queries are dropped.
    generation: u32,
    fetching_offset: Option<usize>,
    list_failed: bool,
    search_timer: Timer,
    thumbs: Thumbs,
    /// Asked for or already here.
    requested: HashSet<u32>,
    pictures: HashMap<u32, Image>,

    updates: Vec<Update>,
    checking: bool,

    /// Runs one operation at a time, because they write to the game folder.
    ops: mpsc::Sender<Job>,
    /// Percent, or `QUEUED`.
    jobs: HashMap<String, i32>,
    /// Nexus pages whose file arrived and is being installed.
    arrived: HashSet<u32>,
    /// Folders of installed mods with a queued operation.
    busy: HashSet<PathBuf>,

    watch: Arc<Mutex<Watch>>,
    /// Nexus pages whose file is awaited, with the mod's name.
    waiting: HashMap<u32, String>,
    /// The rest of "Update all": one page at a time.
    assist_queue: VecDeque<(u32, String)>,

    open: Open,
    toasts: Rc<VecModel<Toast>>,
    next_toast: i32,
    /// Backup keys by toast.
    undo: HashMap<i32, Vec<String>>,
    sizes: (u64, u64),
    clearing_backups: bool,
    presence: mpsc::Sender<Option<Activity>>,
    activity: Option<Activity>,
    exe: Option<PathBuf>,
    app_update: SelfUpdate,
    restart: bool,
    restart_pending: bool,
    pending_ops: usize,

    models: Models,
}

#[derive(Default)]
struct Models {
    explore: Rc<VecModel<ModRow>>,
    installed: Rc<VecModel<InstalledRow>>,
    /// Folder of each row.
    folders: Vec<PathBuf>,
    updates: Rc<VecModel<UpdateRow>>,
    plan: Rc<VecModel<PlanRow>>,
    copies: Rc<VecModel<slint::SharedString>>,
}

/// The open dialog.
#[derive(Default)]
enum Open {
    #[default]
    None,
    Detail(Box<Detail>),
    Plan {
        roots: Vec<Dependency>,
        anyway: bool,
        plan: InstallPlan,
    },
    Waiting(u32),
    ConfirmSteamClose,
}

/// The app's own update; the texts are its version.
#[derive(Default)]
enum SelfUpdate {
    #[default]
    Idle,
    Checking,
    Latest,
    Downloading {
        version: String,
        percent: i32,
    },
    Ready(String),
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum IfSteamRunning {
    Ask,
    Close,
    Leave,
}

struct Detail {
    entry: Entry,
    description: String,
    loading: bool,
    picture: Option<Image>,
    picture_loading: bool,
}

#[derive(Default)]
struct Watch {
    watcher: Watcher,
    downloads: PathBuf,
    /// Whether a thread is polling.
    running: bool,
}

/// What the operations change on disk.
struct Disk {
    game: PathBuf,
    installed: Result<Vec<InstalledMod>>,
    smapi: Option<String>,
    steam: Option<bool>,
}

impl Disk {
    fn read(game: PathBuf) -> Self {
        Self {
            installed: mods::scan(&game.join("Mods")),
            smapi: smapi::installed_version(&game),
            steam: steam_ready(&game),
            game,
        }
    }
}

fn steam_ready(game: &Path) -> Option<bool> {
    let dir = steam::dir_for(game)?;
    Some(steam::configured(&steam::configs(&dir), &game.join(game::SMAPI_EXE)))
}

/// How an entry looks on disk.
#[derive(Default, Clone, Copy)]
struct Have {
    enabled: bool,
    outdated: bool,
}

/// `Have` by lower-case mod ID and by Nexus page.
#[derive(Default)]
struct Haves {
    ids: HashMap<String, Have>,
    pages: HashMap<u32, Have>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut State)) {
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state {
            f(state);
        }
    });
}

/// Runs `f` on the UI thread, then redraws what it changed.
fn post(f: impl FnOnce(&mut State) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with(|s| {
            f(s);
            s.refresh();
        })
    });
}

fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut State, T) + Send + 'static,
) {
    thread::spawn(move || {
        let out = work();
        post(move |s| done(s, out));
    });
}

/// Runs a file dialog off the UI thread, one at a time.
fn pick(
    dialog: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    done: impl FnOnce(&mut State, PathBuf) + Send + 'static,
) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    background(
        move || {
            let picked = dialog();
            OPEN.store(false, Ordering::Relaxed);
            picked
        },
        |s, picked| {
            if let Some(path) = picked {
                done(s, path);
            }
        },
    );
}

/// Changes only the rows that differ, so the focus and the scroll position survive.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    let old = model.row_count();
    let mut rows = rows.into_iter();
    for (i, row) in rows.by_ref().take(old).enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
    model.extend(rows);
}

fn want(id: &str, min_version: Option<&str>) -> Dependency {
    Dependency { id: id.to_owned(), min_version: min_version.map(str::to_owned), required: true }
}

fn nexus_key(m: &InstalledMod) -> Option<u32> {
    m.update_keys.iter().find_map(|key| {
        let (site, id) = key.split_once(':')?;
        let id = id.trim().split('@').next()?;
        site.trim().eq_ignore_ascii_case("nexus").then(|| id.parse().ok())?
    })
}

/// `[text](address)` to `text`.
fn without_links(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(at) = rest.find('[') {
        let link = rest[at + 1..].split_once("](").and_then(|(text, tail)| Some((text, tail.split_once(')')?.1)));
        out.push_str(&rest[..at]);
        match link {
            Some((text, tail)) => {
                out.push_str(text);
                rest = tail;
            }
            None => {
                out.push('[');
                rest = &rest[at + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Whole kilobytes, rounded up.
fn kilobytes(bytes: u64) -> i32 {
    bytes.div_ceil(1024).min(i32::MAX as u64) as i32
}

/// The spelling of `dir` in `copies`, which gets it at the end when it is not there yet.
fn add_copy(copies: &mut Vec<PathBuf>, dir: PathBuf) -> PathBuf {
    if let Some(known) = copies.iter().find(|known| game::same_dir(known, &dir)) {
        return known.clone();
    }
    copies.push(dir.clone());
    dir
}

fn open_path(target: impl AsRef<std::ffi::OsStr>) -> Result<()> {
    Ok(open::that_detached(target)?)
}

/// `exe` is where the app runs from; without it the app does not update itself.
pub fn start(ui: &AppWindow, dirs: Dirs, exe: Option<PathBuf>) {
    let settings = Settings::load(&dirs.config);
    if let Some(lang) = &settings.lang {
        let _ = slint::select_bundled_translation(lang);
    }
    let index = Index::load(INDEX, &dirs.cache).expect("the embedded index is valid");
    let (ops, queue) = mpsc::channel::<Job>();
    thread::spawn(move || queue.into_iter().for_each(|job| job()));
    let thumbs = Thumbs::new(dirs.cache.clone(), |id, picture| {
        post(move |s| {
            s.pictures.insert(id, Image::from_rgba8(picture));
        });
    });
    let mut state = State {
        ui: ui.as_weak(),
        dirs,
        settings,
        game: None,
        game_version: String::new(),
        copies: Vec::new(),
        searching: false,
        smapi: None,
        installed: Vec::new(),
        steam: None,
        steam_busy: false,
        catalog: Catalog::new(index),
        meta: HashMap::new(),
        meta_failed: false,
        refreshing: false,
        entries: Vec::new(),
        total: 0,
        generation: 0,
        fetching_offset: None,
        list_failed: false,
        search_timer: Timer::default(),
        thumbs,
        requested: HashSet::new(),
        pictures: HashMap::new(),
        updates: Vec::new(),
        checking: false,
        ops,
        jobs: HashMap::new(),
        arrived: HashSet::new(),
        busy: HashSet::new(),
        watch: Arc::default(),
        waiting: HashMap::new(),
        assist_queue: VecDeque::new(),
        open: Open::None,
        toasts: Rc::default(),
        next_toast: 0,
        undo: HashMap::new(),
        sizes: (0, 0),
        clearing_backups: false,
        presence: presence::start(),
        activity: None,
        exe,
        app_update: SelfUpdate::default(),
        restart: false,
        restart_pending: false,
        pending_ops: 0,
        models: Models::default(),
    };
    connect(ui, &state);
    accept_drops(ui);

    // A saved folder that is gone or too old is asked for again, never silently replaced.
    if let Some(dir) = state.settings.game_dir.clone().filter(|dir| game::check_dir(dir).is_ok()) {
        state.set_game(dir);
    }
    if state.in_setup() {
        state.search_games();
    }
    if state.settings.onboarded && state.game.is_none() {
        ui.global::<SetupState>().set_step(1);
    }
    state.load_meta();
    state.query();
    if state.catalog.index.stale() {
        state.refresh_index(false);
    }
    if !cfg!(debug_assertions) {
        if let Some(exe) = &state.exe {
            update::clean(exe);
        }
        state.check_app(false);
    }
    state.refresh();
    STATE.set(Some(state));
}

/// Whether the app closed to open again.
pub fn restarting() -> bool {
    STATE.with_borrow(|state| state.as_ref().is_some_and(|s| s.restart))
}

/// Runs `f` on the state and redraws. For callbacks from the interface.
fn act(f: impl FnOnce(&mut State)) {
    with(|s| {
        f(s);
        s.refresh();
    });
}

fn connect(ui: &AppWindow, state: &State) {
    let hub = ui.global::<Hub>();
    hub.set_toasts(ModelRc::from(state.toasts.clone()));
    hub.on_page_changed(|| act(State::page_changed));
    hub.on_play(|| act(State::play));
    hub.on_install_smapi(|| act(State::install_smapi));
    hub.on_setup_steam(|| {
        act(|s| {
            let confirmed = matches!(s.open, Open::ConfirmSteamClose);
            if confirmed {
                s.open = Open::None;
            }
            s.setup_steam(if confirmed { IfSteamRunning::Close } else { IfSteamRunning::Ask });
        })
    });
    hub.on_detect_game(|| act(State::search_games));
    hub.on_choose_game(|| pick(|| rfd::FileDialog::new().pick_folder(), State::change_game));
    hub.on_close_dialog(|| {
        act(|s| {
            // "Update all" was called off.
            if matches!(s.open, Open::Plan { .. }) {
                s.assist_queue.clear();
            }
            s.open = Open::None;
        })
    });
    hub.on_undo(|id| act(|s| s.undo(id)));
    hub.on_dismiss(|id| act(|s| s.dismiss(id)));
    hub.on_check_app_update(|| act(|s| s.check_app(true)));
    hub.on_restart(|| act(State::restart));
    hub.on_sound(|sound| with(|s| s.sound(sound)));

    let setup = ui.global::<SetupState>();
    setup.set_copies(ModelRc::from(state.models.copies.clone()));
    setup.on_choose(|i| {
        act(|s| {
            if let Some(dir) = s.copies.get(i as usize).filter(|dir| s.game.as_ref() != Some(*dir)).cloned() {
                s.change_game(dir);
            }
        })
    });
    setup.on_finish(|| {
        act(|s| {
            s.settings.onboarded = true;
            s.save();
        })
    });

    let explore = ui.global::<ExploreState>();
    explore.set_rows(ModelRc::from(state.models.explore.clone()));
    explore.on_query_changed(|| act(State::query));
    explore.on_search_edited(|| {
        with(|s| s.search_timer.start(TimerMode::SingleShot, Duration::from_millis(300), || act(State::query)))
    });
    explore.on_near_end(|| act(State::more));
    // Called while the list creates its rows, so it must not touch the model.
    explore.on_need_thumb(|i| with(|s| s.need_thumb(i as usize)));
    explore.on_retry(|| {
        act(|s| {
            // Pictures that failed may be asked for again.
            s.requested.retain(|id| s.pictures.contains_key(id));
            s.load_meta();
            s.query();
        })
    });
    explore.on_open(|i| act(|s| s.open_detail(i as usize)));
    explore.on_act(|i| {
        act(|s| {
            if let Some(entry) = s.entries.get(i as usize).cloned() {
                s.act_on(&entry, false);
            }
        })
    });

    let detail = ui.global::<DetailState>();
    detail.on_act(|| {
        act(|s| {
            if let Open::Detail(detail) = &s.open {
                let entry = detail.entry.clone();
                s.act_on(&entry, true);
            }
        })
    });
    detail.on_use_nexus(|| {
        act(|s| {
            if let Open::Detail(detail) = &s.open
                && let Some(page) = detail.entry.nexus
            {
                s.assist(page, detail.entry.name.clone(), true);
            }
        })
    });
    detail.on_open_nexus(|| act(|s| s.browse(|_, entry| Some(nexus_page(entry.nexus?)))));
    detail.on_open_github(|| act(|s| s.browse(State::github)));
    detail.on_open_unofficial(|| act(|s| s.browse(|s, entry| Some(s.unofficial(entry)?.1))));

    let plan = ui.global::<PlanState>();
    plan.set_rows(ModelRc::from(state.models.plan.clone()));
    plan.on_install(|| {
        act(|s| {
            if let Open::Plan { roots, anyway, plan } = std::mem::take(&mut s.open) {
                s.run_plan(roots, anyway, &plan);
                s.start_queue();
            }
        })
    });
    plan.on_act(|i| {
        act(|s| {
            let Open::Plan { plan, .. } = &s.open else { return };
            let first = plan.github.len() + plan.enable.len();
            if let Some(dep) = (i as usize).checked_sub(first).and_then(|i| plan.nexus.get(i)) {
                s.assist(dep.nexus, dep.name.clone(), false);
            }
        })
    });

    let waiting = ui.global::<WaitingState>();
    waiting.on_open_page(|| {
        act(|s| {
            if let Open::Waiting(id) = s.open {
                s.try_open(watch::page_url(id));
            }
        })
    });
    waiting.on_choose_file(|| {
        with(|s| {
            if let Open::Waiting(id) = s.open {
                s.choose_file(Some(id));
            }
        })
    });
    waiting.on_cancel(|| {
        act(|s| {
            if let Open::Waiting(id) = s.open {
                s.assist_queue.clear();
                s.stop_waiting(id);
            }
        })
    });

    let installed = ui.global::<InstalledState>();
    installed.set_rows(ModelRc::from(state.models.installed.clone()));
    installed.on_search_edited(|| act(|_| {}));
    installed.on_toggle(|i| act(|s| s.toggle(i as usize)));
    installed.on_fix(|i| act(|s| s.fix(i as usize)));
    installed.on_uninstall(|i| act(|s| s.uninstall(i as usize)));
    installed.on_open_folder(|i| {
        act(|s| {
            if let (Some(mods), Some(folder)) = (s.mods_dir(), s.models.folders.get(i as usize)) {
                s.try_open(mods.join(folder));
            }
        })
    });
    installed.on_add_file(|| with(|s| s.choose_file(None)));
    installed.on_open_mods(|| {
        act(|s| {
            if let Some(mods) = s.mods_dir() {
                match std::fs::create_dir_all(&mods) {
                    Ok(()) => s.try_open(mods),
                    Err(e) => s.fail(e.into()),
                }
            }
        })
    });

    let updates = ui.global::<UpdatesState>();
    updates.set_rows(ModelRc::from(state.models.updates.clone()));
    updates.on_check(|| act(State::check_updates));
    updates.on_act(|i| act(|s| s.update_row(i as usize)));
    updates.on_update_all(|| act(State::update_all));

    let settings = ui.global::<SettingsState>();
    settings.set_app_version(env!("CARGO_PKG_VERSION").into());
    settings.on_choose_downloads(|| {
        pick(
            || rfd::FileDialog::new().pick_folder(),
            |s, dir| {
                s.settings.downloads_dir = Some(dir);
                s.save();
            },
        )
    });
    settings.on_set_language(|code| {
        act(|s| {
            if let Err(e) = slint::select_bundled_translation(&code) {
                s.fail(Error::new("io", e.to_string()));
            }
            s.settings.lang = Some(code.into());
            s.save();
        })
    });
    settings.on_set_adult(|show| {
        act(|s| {
            s.settings.show_adult = show;
            s.save();
            s.query();
        })
    });
    settings.on_set_muted(|muted| {
        act(|s| {
            s.settings.muted = muted;
            s.sound(Sound::Click);
            s.save();
        })
    });
    settings.on_set_hide_presence(|hide| {
        act(|s| {
            s.settings.hide_presence = hide;
            s.save();
        })
    });
    settings.on_refresh_index(|| act(|s| s.refresh_index(true)));
    settings.on_open_link(|url| act(|s| s.try_open(url.as_str())));
    settings.on_clear_cache(|| {
        with(|s| {
            let cache = s.dirs.cache.clone();
            background(
                move || {
                    let _ = std::fs::remove_dir_all(cache.join("thumbs"));
                    for file in ["nexus-meta.json", "index.json"] {
                        let _ = std::fs::remove_file(cache.join(file));
                    }
                },
                |s, ()| s.measure(),
            )
        })
    });
    settings.on_clear_backups(|| {
        act(|s| {
            s.clearing_backups = true;
            s.op(
                |game| mods::clear_backups(&game.join("Mods")),
                |s, result| {
                    s.clearing_backups = false;
                    // Undo needs the backups.
                    s.drop_undo(0);
                    s.check(result);
                    s.measure();
                },
            )
        })
    });
}

/// winit sends one event per file, so one that is not an archive must not hide the notice.
fn accept_drops(ui: &AppWindow) {
    let weak = ui.as_weak();
    let dropping = move |on| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Hub>().set_dropping(on);
        }
    };
    let window_event = move |_: &slint::Window, event: &WindowEvent| {
        match event {
            WindowEvent::HoveredFile(file) if watch::is_archive(file) => dropping(true),
            WindowEvent::HoveredFileCancelled => dropping(false),
            WindowEvent::DroppedFile(file) => {
                dropping(false);
                act(|s| s.add_file(file.clone(), None));
            }
            _ => {}
        }
        EventResult::Propagate
    };
    ui.window().on_winit_window_event(window_event);
}

fn nexus_page(id: u32) -> String {
    format!("https://www.nexusmods.com/stardewvalley/mods/{id}")
}

impl State {
    fn mods_dir(&self) -> Option<PathBuf> {
        self.game.as_ref().map(|g| g.join("Mods"))
    }

    fn save(&mut self) {
        let result = self.settings.save(&self.dirs.config).map_err(Error::from);
        self.check(result);
    }

    fn try_open(&mut self, target: impl AsRef<std::ffi::OsStr>) {
        let target = target.as_ref().to_owned();
        background(move || open_path(target), State::check);
    }

    /// Queues work on the game folder; `done` sees the folder as the work left it.
    fn op<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Path) -> T + Send + 'static,
        done: impl FnOnce(&mut State, T) + Send + 'static,
    ) {
        let Some(game) = self.game.clone() else { return };
        self.pending_ops += 1;
        let _ = self.ops.send(Box::new(move || {
            let out = work(&game);
            let disk = Disk::read(game);
            post(move |s| {
                s.pending_ops -= 1;
                let (switched, first) = (s.game.as_ref() != Some(&disk.game), s.next_toast);
                s.set_disk(disk);
                done(s, out);
                if switched {
                    s.drop_undo(first);
                }
            });
        }));
    }

    fn set_disk(&mut self, disk: Disk) {
        // The user may have switched folders meanwhile.
        if self.game.as_ref() != Some(&disk.game) {
            return;
        }
        self.smapi = disk.smapi;
        self.steam = disk.steam;
        match disk.installed {
            Ok(installed) => self.installed = installed,
            Err(e) => self.fail(e),
        }
    }

    fn in_setup(&self) -> bool {
        !self.settings.onboarded || self.game.is_none()
    }

    /// Lists every copy of the game. Outside the onboarding, which shows the list, it ends by
    /// going to the first usable one.
    fn search_games(&mut self) {
        if std::mem::replace(&mut self.searching, true) {
            return;
        }
        self.copies.retain(|dir| self.game.as_ref() == Some(dir) || game::is_game_dir(dir));
        let (switch, from) = (!self.in_setup(), self.game.clone());
        thread::spawn(move || {
            let mut found = game::known();
            let known = found.clone();
            post(move |s| s.found_games(known));
            found.extend(game::sweep(Duration::from_secs(10)));
            let usable = found.iter().find(|dir| game::check_dir(dir).is_ok());
            let first = usable.or(found.first()).cloned();
            post(move |s| {
                s.searching = false;
                s.found_games(found);
                // The user may have chosen one meanwhile.
                if switch && s.game == from {
                    match first {
                        Some(dir) => s.change_game(dir),
                        None => s.fail(Error::new("game_not_found", "")),
                    }
                }
            });
        });
    }

    fn found_games(&mut self, found: Vec<PathBuf>) {
        for dir in found {
            add_copy(&mut self.copies, dir);
        }
        if self.game.is_none() && self.settings.game_dir.is_none() {
            let usable = self.copies.iter().find(|dir| game::check_dir(dir).is_ok()).cloned();
            if let Some(dir) = usable {
                self.change_game(dir);
            }
        }
    }

    fn change_game(&mut self, dir: PathBuf) {
        if let Err(e) = game::check_dir(&dir) {
            return self.fail(e);
        }
        self.set_game(dir);
        self.settings.game_dir = self.game.clone();
        self.save();
    }

    fn set_game(&mut self, dir: PathBuf) {
        let dir = add_copy(&mut self.copies, dir);
        if self.game.as_ref() != Some(&dir) {
            // What was asked for the previous game must not be installed in this one.
            self.assist_queue.clear();
            self.drop_undo(0);
            for page in self.waiting.keys().copied().collect::<Vec<_>>() {
                self.stop_waiting(page);
            }
        }
        self.game_version = game::game_version(&dir).unwrap_or_default();
        self.game = Some(dir.clone());
        // Until the new folder is read.
        self.smapi = None;
        self.installed.clear();
        self.steam = None;
        self.updates.clear();
        // An answer for the previous game is dropped.
        self.checking = false;
        let (from, opened, sounds) = (dir.clone(), dir.clone(), dir.clone());
        thread::spawn(move || sound::load(&sounds));
        background(
            move || art::load(&dir),
            move |s, pieces| {
                if let (Some(ui), Ok(pieces), true) = (s.ui.upgrade(), pieces, s.game == Some(from)) {
                    art::apply(&ui.global::<Art>(), pieces);
                }
            },
        );
        self.op(
            |game| install::cleanup_tmp(&game.join("Mods")),
            move |s, ()| {
                if s.game == Some(opened) {
                    s.check_updates();
                }
            },
        );
        self.measure();
    }

    fn page_changed(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let page = ui.global::<Hub>().get_page();
        if page == Page::Settings {
            self.measure();
        }
        if let (Page::Installed | Page::Settings, Some(game)) = (page, self.game.clone()) {
            background(move || Disk::read(game), Self::set_disk);
        }
    }

    fn measure(&mut self) {
        let (cache, mods) = (self.dirs.cache.clone(), self.mods_dir());
        background(
            move || (mods::size(&cache), mods.map_or(0, |m| mods::backups(&m).iter().map(|b| b.size).sum())),
            |s, sizes| s.sizes = sizes,
        );
    }

    fn play(&mut self) {
        match self.game.clone() {
            Some(game) if self.smapi.is_some() => self.check(game::launch(&game)),
            Some(_) => self.install_smapi(),
            None => {}
        }
    }

    /// Of the installation for the current game: percent, or `QUEUED`.
    fn smapi_progress(&self) -> Option<i32> {
        self.jobs.get(&smapi_job(self.game.as_ref()?)).copied()
    }

    fn install_smapi(&mut self) {
        let Some(from) = self.game.clone() else { return };
        let job = smapi_job(&from);
        if self.jobs.contains_key(&job) {
            return;
        }
        self.jobs.insert(job.clone(), QUEUED);
        let release = self.catalog.index.smapi.clone();
        let key = job.clone();
        self.op(
            move |game| smapi::install(game, &release, &ops::percent(|p| report(&key, p))),
            move |s, result| {
                s.jobs.remove(&job);
                match result {
                    Ok(()) => {
                        s.sound(Sound::Done);
                        if s.game.as_ref() == Some(&from) {
                            s.setup_steam(IfSteamRunning::Leave);
                        }
                    }
                    Err(e) => s.fail(e),
                }
            },
        );
    }

    fn setup_steam(&mut self, if_running: IfSteamRunning) {
        let Some(game) = self.game.clone() else { return };
        if self.smapi.is_none() || self.steam != Some(false) || std::mem::replace(&mut self.steam_busy, true) {
            return;
        }
        let from = game.clone();
        let close_within = (if_running == IfSteamRunning::Close).then_some(Duration::from_secs(60));
        background(
            move || {
                let result = match steam::dir_for(&game) {
                    Some(dir) => {
                        let (configs, exe) = (steam::configs(&dir), game.join(game::SMAPI_EXE));
                        steam::setup(&configs, &exe, &steam::System(dir), close_within)
                    }
                    None => Ok(Setup::Unchanged),
                };
                (result, steam_ready(&game))
            },
            move |s, (result, ready)| {
                s.steam_busy = false;
                if s.game == Some(from) {
                    s.steam = ready;
                }
                match result {
                    Ok(Setup::Changed) => s.toast(ToastKind::Steam, "", String::new(), 1, Vec::new()),
                    Ok(Setup::SteamOpen) if if_running == IfSteamRunning::Ask && matches!(s.open, Open::None) => {
                        s.open = Open::ConfirmSteamClose;
                    }
                    Ok(Setup::SteamOpen | Setup::Unchanged) => {}
                    Err(e) => s.fail(e),
                }
            },
        );
    }

    /// Looks for a newer version of the app and puts it in place of this one.
    fn check_app(&mut self, manual: bool) {
        if matches!(self.app_update, SelfUpdate::Checking | SelfUpdate::Downloading { .. } | SelfUpdate::Ready(_)) {
            return;
        }
        let Some(exe) = self.exe.clone() else { return };
        self.app_update = SelfUpdate::Checking;
        background(
            move || {
                let Some(package) = update::check(env!("CARGO_PKG_VERSION"))? else { return Ok(None) };
                let progress = ops::percent(|percent| {
                    let version = package.version.clone();
                    post(move |s| s.app_update = SelfUpdate::Downloading { version, percent });
                });
                progress(0, package.size);
                update::install(&package, &exe, &progress)?;
                Ok(Some(package.version.clone()))
            },
            move |s, result: Result<Option<String>>| match result {
                Ok(None) => s.app_update = SelfUpdate::Latest,
                Ok(Some(version)) => {
                    s.app_update = SelfUpdate::Ready(version.clone());
                    s.toast(ToastKind::AppUpdate, "", version, 1, Vec::new());
                }
                Err(e) => {
                    s.app_update = SelfUpdate::Failed;
                    if manual {
                        s.fail(e);
                    }
                }
            },
        );
    }

    /// Opens the app again once all work is done, also what was asked for meanwhile.
    fn restart(&mut self) {
        self.restart_pending = true;
        if self.steam_busy || self.pending_ops > 0 {
            return Timer::single_shot(Duration::from_millis(100), || with(State::restart));
        }
        self.restart = true;
        let _ = slint::quit_event_loop();
    }

    fn sound(&self, sound: Sound) {
        if !self.settings.muted {
            sound::play(sound);
        }
    }

    fn check(&mut self, result: Result<()>) {
        if let Err(e) = result {
            self.fail(e);
        }
    }

    fn fail(&mut self, e: Error) {
        let shown = self.toasts.iter().any(|t| t.kind == ToastKind::Error && t.code == e.code && t.detail == e.detail);
        if !shown {
            self.toast(ToastKind::Error, e.code, e.detail, 1, Vec::new());
        }
    }

    fn toast(&mut self, kind: ToastKind, code: &str, detail: String, count: usize, undo: Vec<String>) {
        self.sound(match kind {
            ToastKind::Error => Sound::Error,
            ToastKind::Uninstalled => Sound::Removed,
            ToastKind::Installed | ToastKind::Updated | ToastKind::Steam | ToastKind::AppUpdate => Sound::Done,
        });
        let id = self.next_toast;
        self.next_toast += 1;
        self.toasts.push(Toast {
            id,
            kind,
            code: code.into(),
            detail: detail.into(),
            count: count as i32,
            undo: !undo.is_empty(),
        });
        // More would cover the page.
        while self.toasts.row_count() > 3 {
            // Errors go last, because the others close on their own.
            let row = self.toasts.iter().take(3).position(|t| t.kind != ToastKind::Error).unwrap_or(0);
            let removed = self.toasts.remove(row);
            self.undo.remove(&removed.id);
        }
        if !undo.is_empty() {
            self.undo.insert(id, undo);
        }
        if kind != ToastKind::Error {
            Timer::single_shot(Duration::from_secs(8), move || act(|s| s.dismiss(id)));
        }
    }

    fn dismiss(&mut self, id: i32) {
        self.undo.remove(&id);
        if let Some(row) = self.toasts.iter().position(|t| t.id == id) {
            self.toasts.remove(row);
        }
    }

    /// Dismisses the toasts from number `first` on that offer Undo. Copies of the game share their
    /// backup keys, so after a switch Undo would replace the other copy's mod.
    fn drop_undo(&mut self, first: i32) {
        for id in self.undo.keys().copied().filter(|id| *id >= first).collect::<Vec<_>>() {
            self.dismiss(id);
        }
    }

    fn undo(&mut self, id: i32) {
        if let Some(keys) = self.undo.remove(&id) {
            self.op(move |game| ops::restore(&game.join("Mods"), &keys), State::check);
        }
        self.dismiss(id);
    }

    fn report(&mut self, outcome: Outcome, announce: bool) {
        if let Some((name, _)) = outcome.replaced.first().cloned() {
            let keys: Vec<String> = outcome.replaced.into_iter().map(|(_, key)| key).collect();
            self.toast(ToastKind::Updated, "", name, keys.len(), keys);
        }
        if let Some(name) = outcome.added.first() {
            if announce {
                self.toast(ToastKind::Installed, "", name.clone(), outcome.added.len(), Vec::new());
            } else {
                self.sound(Sound::Done);
            }
        }
        if let Some(e) = outcome.error {
            self.fail(e);
        }
    }

    fn load_meta(&mut self) {
        let (cache, pages) = (self.dirs.cache.clone(), self.catalog.pages());
        background(
            move || nexus::cached_metadata(&cache, &pages),
            |s, result| {
                s.meta_failed = result.is_err();
                if let Ok(found) = result {
                    s.meta = found.into_iter().map(|m| (m.id, m)).collect();
                    if !s.on_nexus() || s.showing_index_fallback() {
                        s.list_index();
                    }
                }
            },
        );
    }

    fn refresh_index(&mut self, report: bool) {
        if std::mem::replace(&mut self.refreshing, true) {
            return;
        }
        let cache = self.dirs.cache.clone();
        background(
            move || Index::refresh(&cache),
            move |s, result| {
                s.refreshing = false;
                match result {
                    Ok(index) if index.generated_at > s.catalog.index.generated_at => {
                        s.catalog = Catalog::new(index);
                        s.load_meta();
                        s.query();
                    }
                    Ok(_) => {}
                    Err(e) if report => s.fail(e),
                    Err(_) => {}
                }
            },
        );
    }

    fn on_nexus(&self) -> bool {
        self.ui.upgrade().is_some_and(|ui| !ui.global::<ExploreState>().get_one_click())
    }

    fn showing_index_fallback(&self) -> bool {
        self.list_failed && !self.entries.iter().any(|e| e.whole_page)
    }

    fn list_index(&mut self) {
        self.entries = self.catalog.github(&self.current_query(), &self.meta);
    }

    fn current_query(&self) -> Query {
        let Some(ui) = self.ui.upgrade() else { return Query::default() };
        let explore = ui.global::<ExploreState>();
        Query {
            search: explore.get_search().into(),
            category: Some(explore.get_category().into()).filter(|c: &String| !c.is_empty()),
            sort: match explore.get_sort() {
                1 => Sort::Updated,
                2 => Sort::Created,
                3 => Sort::Endorsements,
                4 => Sort::Name,
                _ => Sort::Downloads,
            },
            offset: 0,
            adult: self.settings.show_adult,
        }
    }

    /// Lists again from the start.
    fn query(&mut self) {
        self.search_timer.stop();
        self.generation += 1;
        self.fetching_offset = None;
        let showing_index_fallback = self.showing_index_fallback();
        self.list_failed = showing_index_fallback && self.on_nexus();
        if !self.on_nexus() || showing_index_fallback {
            self.list_index();
        } else {
            // Old rows stay until the answer, except those of the other list.
            self.entries.retain(|e| e.whole_page);
        }
        if self.on_nexus() {
            self.fetch(0);
        }
    }

    fn more(&mut self) {
        if self.on_nexus() && self.fetching_offset.is_none() && !self.list_failed && self.entries.len() < self.total {
            self.fetch(self.entries.len());
        }
    }

    fn fetch(&mut self, offset: usize) {
        self.fetching_offset = Some(offset);
        let generation = self.generation;
        let query = Query { offset: offset as u32, ..self.current_query() };
        background(
            move || nexus::list(&query),
            move |s, result| {
                if s.generation != generation {
                    return;
                }
                s.fetching_offset = None;
                match result {
                    Ok((pages, total)) => {
                        s.list_failed = false;
                        // A page without rows is the end, whatever the total says.
                        s.total = if pages.is_empty() { 0 } else { total as usize };
                        s.entries.truncate(offset);
                        s.entries.extend(pages.into_iter().map(|p| s.catalog.page(p)));
                        if s.entries.len() >= s.total {
                            s.entries.extend(s.catalog.github_only(&s.current_query(), &s.meta));
                        }
                    }
                    Err(_) => {
                        s.list_failed = true;
                        if offset == 0 {
                            s.list_index();
                        }
                    }
                }
            },
        );
    }

    fn need_thumb(&mut self, i: usize) {
        let Some((id, url)) = self.entries.get(i).and_then(|e| Some((e.nexus?, e.picture.clone()?))) else { return };
        if self.requested.insert(id) {
            self.thumbs.request(id, url, self.pixels(112, 72));
        }
    }

    fn pixels(&self, w: u32, h: u32) -> (u32, u32) {
        let scale = self.ui.upgrade().map_or(1., |ui| ui.window().scale_factor());
        ((w as f32 * scale).round() as u32, (h as f32 * scale).round() as u32)
    }

    /// First match wins.
    fn state_of(&self, entry: &Entry, haves: &Haves) -> (InstallState, i32) {
        let is_smapi = entry.nexus == Some(SMAPI_PAGE);
        let job = if is_smapi {
            self.smapi_progress()
        } else {
            entry.url.as_ref().and_then(|url| self.jobs.get(url).copied())
        };
        if let Some(percent) = job {
            return if percent == QUEUED { (InstallState::Queued, 0) } else { (InstallState::Downloading, percent) };
        }
        if is_smapi {
            let state = match self.smapi {
                None => InstallState::Install,
                Some(_) if self.smapi_outdated() => InstallState::Update,
                Some(_) => InstallState::Installed,
            };
            return (state, 0);
        }
        if let Some(state) = entry.nexus.and_then(|n| self.assist_state(n)) {
            return (state, 0);
        }
        let by_id = entry.ids.iter().filter_map(|id| haves.ids.get(&id.to_ascii_lowercase()));
        let by_page = entry.nexus.filter(|_| entry.whole_page).and_then(|n| haves.pages.get(&n));
        let have = by_id.chain(by_page).copied().reduce(|a, b| Have {
            enabled: a.enabled || b.enabled,
            outdated: a.outdated || b.outdated,
        });
        let state = match have {
            Some(have) if have.outdated => InstallState::Update,
            Some(have) if !have.enabled => InstallState::Enable,
            Some(_) => InstallState::Installed,
            None if entry.incompatible => InstallState::Incompatible,
            None if !entry.roots.is_empty() => InstallState::Install,
            None => InstallState::Nexus,
        };
        (state, 0)
    }

    fn assist_state(&self, page: u32) -> Option<InstallState> {
        if self.arrived.contains(&page) {
            Some(InstallState::Queued)
        } else {
            self.waiting.contains_key(&page).then_some(InstallState::Waiting)
        }
    }

    fn haves(&self) -> Haves {
        let mut haves = Haves::default();
        let updates = self.pending_updates();
        for m in self.installed.iter().filter(|m| m.problem.is_none()) {
            let outdated = updates.iter().any(|u| u.id.eq_ignore_ascii_case(&m.id));
            let add = |have: &mut Have| {
                have.enabled |= m.enabled;
                have.outdated |= outdated;
            };
            add(haves.ids.entry(m.id.to_ascii_lowercase()).or_default());
            if let Some(page) = nexus_key(m) {
                add(haves.pages.entry(page).or_default());
            }
        }
        haves
    }

    /// The installed mods an entry stands for.
    fn copies(&self, entry: &Entry) -> impl Iterator<Item = &InstalledMod> {
        self.installed.iter().filter(move |m| {
            m.problem.is_none()
                && (entry.ids.iter().any(|id| id.eq_ignore_ascii_case(&m.id))
                    || entry.whole_page && entry.nexus.is_some() && nexus_key(m) == entry.nexus)
        })
    }

    /// The button of a mod was pressed, in the list or in its dialog.
    fn act_on(&mut self, entry: &Entry, in_dialog: bool) {
        match self.state_of(entry, &self.haves()).0 {
            InstallState::Queued | InstallState::Downloading => {}
            InstallState::Install | InstallState::Update if entry.nexus == Some(SMAPI_PAGE) => self.install_smapi(),
            InstallState::Waiting => self.open = entry.nexus.map_or(Open::None, Open::Waiting),
            InstallState::Update => {
                let ids: Vec<String> = self.copies(entry).map(|m| m.id.to_ascii_lowercase()).collect();
                let updates = self.pending_updates().into_iter();
                let updates: Vec<Update> =
                    updates.filter(|u| ids.contains(&u.id.to_ascii_lowercase())).cloned().collect();
                self.update(updates);
            }
            InstallState::Enable => {
                let roots = self.copies(entry).map(|m| want(&m.id, None)).collect();
                self.propose(roots, false);
            }
            InstallState::Install if !in_dialog && entry.nexus_is_newer() => self.show_detail(entry.clone()),
            InstallState::Install => self.propose(entry.roots.iter().map(|id| want(id, None)).collect(), false),
            InstallState::Incompatible if in_dialog => {
                let release = entry.ids.iter().find(|id| self.catalog.index.release(id).is_some());
                match (release, entry.nexus) {
                    (Some(id), _) => self.propose(vec![want(id, None)], true),
                    (None, Some(page)) => self.assist(page, entry.name.clone(), true),
                    (None, None) => {}
                }
            }
            InstallState::Installed | InstallState::Incompatible => self.show_detail(entry.clone()),
            InstallState::Nexus => {
                if let Some(page) = entry.nexus {
                    self.assist(page, entry.name.clone(), true);
                }
            }
        }
    }

    fn open_detail(&mut self, i: usize) {
        if let Some(entry) = self.entries.get(i).cloned() {
            self.show_detail(entry);
        }
    }

    fn show_detail(&mut self, entry: Entry) {
        let page = entry.nexus;
        self.open = Open::Detail(Box::new(Detail {
            description: entry.summary.clone(),
            loading: page.is_some(),
            picture_loading: page.is_some(),
            picture: page.and_then(|p| self.pictures.get(&p).cloned()),
            entry,
        }));
        let Some(page) = page else { return };
        let size = self.pixels(336, 216);
        let current = move |s: &mut State, f: &mut dyn FnMut(&mut Detail)| {
            if let Open::Detail(detail) = &mut s.open
                && detail.entry.nexus == Some(page)
            {
                f(detail);
            }
        };
        thread::spawn(move || {
            let result = nexus::detail(page);
            let picture = result.as_ref().ok().and_then(|d| d.picture_url.clone());
            post(move |s| {
                current(s, &mut |detail| {
                    detail.loading = false;
                    if let Ok(found) = &result
                        && !found.description.is_empty()
                    {
                        detail.description.clone_from(&found.description);
                    }
                });
                if let Err(e) = result {
                    s.fail(e);
                }
            });
            let picture = picture.and_then(|url| thumbs::load(&url, None, size));
            post(move |s| {
                current(s, &mut |detail| {
                    detail.picture_loading = false;
                    if let Some(picture) = &picture {
                        detail.picture = Some(Image::from_rgba8(picture.clone()));
                    }
                })
            });
        });
    }

    /// Opens the address `find` gives for the entry in the dialog.
    fn browse(&mut self, find: impl FnOnce(&Self, &Entry) -> Option<String>) {
        if let Open::Detail(detail) = &self.open
            && let Some(url) = find(self, &detail.entry)
        {
            self.try_open(url);
        }
    }

    fn github(&self, entry: &Entry) -> Option<String> {
        let index = &self.catalog.index;
        let repo = entry.ids.iter().find_map(|id| {
            let release = index.release(id).map(|r| r.repo.clone());
            release.or_else(|| index.info(id)?.github.clone())
        })?;
        Some(format!("https://github.com/{repo}"))
    }

    /// Version and address, while the official version does not work.
    fn unofficial(&self, entry: &Entry) -> Option<(String, String)> {
        if !entry.incompatible {
            return None;
        }
        let found = entry.ids.iter().find_map(|id| self.catalog.index.info(id)?.unofficial.clone())?;
        found.url.starts_with("https://").then_some((found.version, found.url))
    }

    /// Plans `roots`; asks first when that takes more than one step.
    fn propose(&mut self, roots: Vec<Dependency>, anyway: bool) {
        let plan = install::plan(&roots, anyway, &self.installed, &self.catalog.index);
        match (&plan.github[..], &plan.nexus[..], &plan.enable[..], &plan.unknown[..]) {
            ([], [], [], []) => {}
            ([], [page], [], []) => self.assist(page.nexus, page.name.clone(), true),
            ([_], [], [], []) | ([], [], [_], []) => self.run_plan(roots, anyway, &plan),
            _ => self.open = Open::Plan { roots, anyway, plan },
        }
    }

    fn run_plan(&mut self, roots: Vec<Dependency>, anyway: bool, plan: &InstallPlan) {
        let urls: Vec<String> = plan.github.iter().map(|r| r.url.clone()).collect();
        for url in &urls {
            self.jobs.entry(url.clone()).or_insert(QUEUED);
        }
        let (cache, index) = (self.dirs.cache.clone(), self.catalog.index.clone());
        self.op(
            move |game| ops::install_roots(&game.join("Mods"), &cache, &roots, anyway, &index, &report),
            move |s, outcome| {
                for url in &urls {
                    s.jobs.remove(url);
                }
                s.report(outcome, false);
            },
        );
    }

    fn install_file(&mut self, archive: PathBuf, page: Option<u32>) {
        self.arrived.extend(page);
        self.op(
            move |game| ops::install_file(&game.join("Mods"), &archive),
            move |s, outcome| {
                if let Some(page) = page {
                    s.arrived.remove(&page);
                }
                s.report(outcome, true);
            },
        );
    }

    fn add_file(&mut self, file: PathBuf, page: Option<u32>) {
        if self.game.is_none() {
            return self.fail(Error::new("game_not_found", ""));
        }
        let page = page.or_else(|| self.waiting.keys().copied().find(|page| watch::is_archive_of(&file, *page)));
        // Its name may not tell, but the dialog asks for this file.
        let page = page.or(if let Open::Waiting(page) = self.open { Some(page) } else { None });
        if let Some(page) = page {
            self.stop_waiting(page);
        }
        self.install_file(file, page);
        self.start_queue();
    }

    /// `page` is the Nexus mod the file is for.
    fn choose_file(&mut self, page: Option<u32>) {
        let downloads = self.settings.downloads();
        pick(
            move || {
                let dialog = rfd::FileDialog::new().add_filter("zip, 7z, rar", &["zip", "7z", "rar"]);
                dialog.set_directory(downloads).pick_file()
            },
            move |s, file| s.add_file(file, page),
        );
    }

    /// Opens the mod's page and waits for its file. `show` opens the dialog that explains it.
    fn assist(&mut self, page: u32, name: String, show: bool) {
        if !self.waiting.contains_key(&page) {
            let downloads = self.settings.downloads();
            let mut watch = self.watch.lock().unwrap();
            let added = watch.watcher.add(page, &downloads, Instant::now());
            watch.downloads = downloads;
            if added.is_ok() && !std::mem::replace(&mut watch.running, true) {
                let watch = self.watch.clone();
                thread::spawn(move || poll(&watch));
            }
            drop(watch);
            if let Err(e) = added {
                return self.fail(e);
            }
            self.waiting.insert(page, name);
        }
        self.try_open(watch::page_url(page));
        if show {
            self.open = Open::Waiting(page);
        }
    }

    fn stop_waiting(&mut self, page: u32) {
        self.watch.lock().unwrap().watcher.cancel(page);
        self.waiting.remove(&page);
        if matches!(self.open, Open::Waiting(id) if id == page) {
            self.open = Open::None;
        }
    }

    fn start_queue(&mut self) {
        // An open plan must not be replaced; confirming it starts the queue.
        if !matches!(self.open, Open::Plan { .. })
            && self.waiting.is_empty()
            && let Some((page, name)) = self.assist_queue.pop_front()
        {
            self.assist(page, name, true);
        }
    }

    fn folder(&self, row: usize) -> Option<PathBuf> {
        self.models.folders.get(row).filter(|f| !self.busy.contains(*f)).cloned()
    }

    fn installed_at(&self, folder: &Path) -> Option<&InstalledMod> {
        self.installed.iter().find(|m| m.folder == folder)
    }

    fn toggle(&mut self, row: usize) {
        let Some(folder) = self.folder(row) else { return };
        let Some(on) = self.installed_at(&folder).map(|m| !m.enabled) else { return };
        self.busy.insert(folder.clone());
        let target = folder.clone();
        self.op(
            move |game| mods::set_enabled(&game.join("Mods"), &target, on),
            move |s, result| {
                s.busy.remove(&folder);
                s.check(result);
            },
        );
    }

    fn uninstall(&mut self, row: usize) {
        let Some(folder) = self.folder(row) else { return };
        let Some(name) = self.installed_at(&folder).map(|m| m.name.clone()) else { return };
        self.busy.insert(folder.clone());
        let target = folder.clone();
        self.op(
            move |game| mods::uninstall(&game.join("Mods"), &target),
            move |s, result| {
                s.busy.remove(&folder);
                match result {
                    Ok(key) => s.toast(ToastKind::Uninstalled, "", name, 1, vec![key]),
                    Err(e) => s.fail(e),
                }
            },
        );
    }

    fn fix(&mut self, row: usize) {
        let missing = mods::missing(&self.installed);
        let found = self.folder(row).and_then(|f| missing.get(&self.installed_at(&f)?.id).cloned());
        if let Some(roots) = found {
            self.propose(roots, false);
        }
    }

    fn check_updates(&mut self) {
        if self.game.is_none() || std::mem::replace(&mut self.checking, true) {
            return;
        }
        let from = self.game.clone();
        let (installed, index) = (self.installed.clone(), self.catalog.index.clone());
        let smapi = self.smapi.clone().unwrap_or_else(|| index.smapi.version.clone());
        let version = self.game_version.clone();
        background(
            move || match smapi::updates(&installed, &index, &smapi, &version) {
                Ok(updates) => (updates, None),
                Err(e) => (smapi::index_updates(&installed, &index), Some(e)),
            },
            move |s, (updates, error)| {
                if s.game != from {
                    return;
                }
                s.checking = false;
                s.updates = updates;
                if let Some(e) = error {
                    s.fail(e);
                }
            },
        );
    }

    /// Those not installed since the check.
    fn pending_updates(&self) -> Vec<&Update> {
        let newer = |u: &&Update| {
            mods::find(&self.installed, &u.id).is_some_and(|m| version::newer(&u.version, &m.version))
        };
        self.updates.iter().filter(newer).collect()
    }

    fn smapi_outdated(&self) -> bool {
        self.smapi.as_ref().is_some_and(|v| version::newer(&self.catalog.index.smapi.version, v))
    }

    fn update_row(&mut self, row: usize) {
        let first = usize::from(self.smapi_outdated());
        if row < first {
            return self.install_smapi();
        }
        let Some(update) = self.pending_updates().get(row - first).map(|u| (*u).clone()) else { return };
        match &update.source {
            Source::Nexus(page) if self.waiting.contains_key(page) => self.open = Open::Waiting(*page),
            Source::Nexus(page) if self.arrived.contains(page) => {}
            Source::Github(release) if self.jobs.contains_key(&release.url) => {}
            _ => self.update(vec![update]),
        }
    }

    fn update_all(&mut self) {
        if self.smapi_outdated() {
            self.install_smapi();
        }
        self.update(self.pending_updates().into_iter().cloned().collect());
    }

    fn update(&mut self, updates: Vec<Update>) {
        let mut roots = Vec::new();
        for update in &updates {
            match &update.source {
                Source::Github(release) if self.jobs.contains_key(&release.url) => {}
                Source::Github(_) => roots.push(want(&update.id, Some(&update.version))),
                Source::Nexus(page) => {
                    // Several mods can come from one page.
                    let known = self.waiting.contains_key(page)
                        || self.arrived.contains(page)
                        || self.assist_queue.iter().any(|(p, _)| p == page);
                    if !known {
                        self.assist_queue.push_back((*page, update.name.clone()));
                    }
                }
                Source::Url(url) if updates.len() == 1 => self.try_open(url),
                // "Update all" does not open a pile of web pages.
                Source::Url(_) => {}
            }
        }
        if !roots.is_empty() {
            let plan = install::plan(&roots, false, &self.installed, &self.catalog.index);
            let expected = plan.github.len() <= roots.len() && plan.enable.is_empty();
            if expected && plan.nexus.is_empty() && plan.unknown.is_empty() {
                self.run_plan(roots, false, &plan);
            } else {
                self.open = Open::Plan { roots, anyway: false, plan };
                // The queue starts after the dialog.
                return;
            }
        }
        self.start_queue();
    }

    /// Brings every page in line with the state. Cheap enough for each percent of a download.
    fn refresh(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let haves = self.haves();
        self.refresh_hub(&ui);
        self.refresh_explore(&ui, &haves);
        self.refresh_installed(&ui);
        self.refresh_updates(&ui);
        self.refresh_settings(&ui);
        self.refresh_dialog(&ui, &haves);
        self.refresh_presence(&ui);
    }

    fn refresh_presence(&mut self, ui: &AppWindow) {
        let (hub, tr) = (ui.global::<Hub>(), ui.global::<Tr>());
        let activity = (!self.settings.hide_presence).then(|| Activity {
            doing: tr.invoke_presence_doing(hub.get_page(), hub.get_setup()).into(),
            mods: tr.invoke_presence_mods(ui.global::<InstalledState>().get_active()).into(),
        });
        if activity != self.activity {
            self.activity.clone_from(&activity);
            let _ = self.presence.send(activity);
        }
    }

    fn refresh_hub(&self, ui: &AppWindow) {
        let hub = ui.global::<Hub>();
        hub.set_setup(self.in_setup());
        hub.set_searching(self.searching);
        hub.set_smapi_installed(self.smapi.is_some());
        sync(&self.models.copies, self.copies.iter().map(|dir| dir.to_string_lossy().as_ref().into()).collect());
        hub.set_steam(match (self.steam, &self.smapi) {
            (None, _) => SteamStatus::None,
            (Some(_), None) => SteamStatus::NoSmapi,
            (Some(false), Some(_)) => SteamStatus::Pending,
            (Some(true), Some(_)) => SteamStatus::Done,
        });
        hub.set_steam_busy(self.steam_busy);
        hub.set_restart_pending(self.restart_pending);
        hub.set_smapi_progress(self.smapi_progress().unwrap_or(-2));
        let (update, version, percent) = match &self.app_update {
            SelfUpdate::Idle => (AppUpdate::Idle, "", 0),
            SelfUpdate::Checking => (AppUpdate::Checking, "", 0),
            SelfUpdate::Latest => (AppUpdate::Latest, "", 0),
            SelfUpdate::Downloading { version, percent } => (AppUpdate::Downloading, version.as_str(), *percent),
            SelfUpdate::Ready(version) => (AppUpdate::Ready, version.as_str(), 0),
            SelfUpdate::Failed => (AppUpdate::Failed, "", 0),
        };
        hub.set_update(update);
        hub.set_update_version(version.into());
        hub.set_update_progress(percent);
    }

    fn refresh_explore(&self, ui: &AppWindow, haves: &Haves) {
        let row = |entry: &Entry| {
            let (state, progress) = self.state_of(entry, haves);
            ModRow {
                // Changes when the picture's address arrives, because that makes the row ask for it.
                id: slint::format!("{} {} {}", entry.nexus.unwrap_or(0), entry.name, entry.picture.is_some()),
                name: entry.name.as_str().into(),
                summary: entry.summary.lines().next().unwrap_or_default().into(),
                author: entry.author.as_str().into(),
                downloads: entry.downloads.min(i32::MAX as u64) as i32,
                category: entry.category.as_str().into(),
                both: entry.both(),
                thumb: entry.nexus.and_then(|n| self.pictures.get(&n).cloned()).unwrap_or_default(),
                state,
                progress,
            }
        };
        sync(&self.models.explore, self.entries.iter().map(row).collect());
        let explore = ui.global::<ExploreState>();
        explore.set_loading(self.fetching_offset == Some(0));
        explore.set_loading_more(self.fetching_offset.is_some_and(|offset| offset > 0));
        explore.set_failed(if self.on_nexus() { self.list_failed } else { self.meta_failed });
    }

    fn refresh_installed(&mut self, ui: &AppWindow) {
        let page = ui.global::<InstalledState>();
        let missing = mods::missing(&self.installed);
        let mut shown: Vec<&InstalledMod> = self.installed.iter().filter(|m| !m.bundled).collect();
        let lacks = |m: &InstalledMod| m.enabled && m.problem.is_none() && missing.contains_key(&m.id);
        let broken = |m: &&&InstalledMod| m.problem.is_some() || lacks(m);
        page.set_total(shown.len() as i32);
        page.set_active(shown.iter().filter(|m| m.enabled && m.problem.is_none()).count() as i32);
        page.set_problems(shown.iter().filter(broken).count() as i32);

        let search = page.get_search().to_lowercase();
        shown.retain(|m| format!("{} {} {}", m.name, m.author, m.id).to_lowercase().contains(search.trim()));
        shown.sort_by_cached_key(|m| m.name.to_lowercase());
        let row = |m: &&InstalledMod| {
            let lacking = missing.get(&m.id).filter(|_| lacks(m));
            let names = lacking.map(|l| l.iter().map(|d| self.catalog.name(&d.id)).collect::<Vec<_>>().join(", "));
            InstalledRow {
                name: m.name.as_str().into(),
                author: m.author.as_str().into(),
                version: m.version.as_str().into(),
                content_pack: m.content_pack,
                enabled: m.enabled,
                problem: m.problem.unwrap_or(if lacking.is_some() { "missing" } else { "" }).into(),
                missing: names.unwrap_or_default().into(),
                busy: self.busy.contains(&m.folder),
            }
        };
        sync(&self.models.installed, shown.iter().map(row).collect());
        self.models.folders = shown.iter().map(|m| m.folder.clone()).collect();
    }

    fn refresh_updates(&self, ui: &AppWindow) {
        let job = |progress: Option<i32>| match progress {
            Some(QUEUED) => (InstallState::Queued, 0),
            Some(percent) => (InstallState::Downloading, percent),
            None => (InstallState::Update, 0),
        };
        let mut rows = Vec::new();
        if self.smapi_outdated() {
            let (state, progress) = job(self.smapi_progress());
            rows.push(UpdateRow {
                name: "SMAPI".into(),
                old: self.smapi.as_deref().unwrap_or_default().into(),
                new: self.catalog.index.smapi.version.as_str().into(),
                source: "GitHub".into(),
                state,
                progress,
            });
        }
        rows.extend(self.pending_updates().into_iter().map(|u| {
            let (source, (state, progress)) = match &u.source {
                Source::Github(release) => ("GitHub", job(self.jobs.get(&release.url).copied())),
                Source::Nexus(page) => ("Nexus", (self.assist_state(*page).unwrap_or(InstallState::Update), 0)),
                Source::Url(url) => (url.as_str(), (InstallState::Update, 0)),
            };
            UpdateRow {
                name: u.name.as_str().into(),
                old: u.installed.as_str().into(),
                new: u.version.as_str().into(),
                source: source.into(),
                state,
                progress,
            }
        }));
        ui.global::<Hub>().set_update_count(rows.len() as i32);
        ui.global::<UpdatesState>().set_checking(self.checking);
        sync(&self.models.updates, rows);
    }

    fn refresh_settings(&self, ui: &AppWindow) {
        let page = ui.global::<SettingsState>();
        let text = |p: &Path| slint::SharedString::from(p.to_string_lossy().as_ref());
        let index = &self.catalog.index;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        page.set_game_dir(self.game.as_deref().map(text).unwrap_or_default());
        page.set_downloads_dir(text(&self.settings.downloads()));
        page.set_show_adult(self.settings.show_adult);
        page.set_muted(self.settings.muted);
        page.set_hide_presence(self.settings.hide_presence);
        page.set_smapi_version(self.smapi.as_deref().unwrap_or_default().into());
        page.set_smapi_latest(index.smapi.version.as_str().into());
        let exe = self.game.as_ref().map(|g| g.join(game::SMAPI_EXE)).unwrap_or_default();
        page.set_launch_options(slint::format!("\"{}\" %command%", exe.display()));
        page.set_index_hours((now.saturating_sub(index.generated_at) / 3600).min(i32::MAX as u64) as i32);
        page.set_index_mods(index.mods.len() as i32);
        page.set_refreshing(self.refreshing);
        page.set_cache_size(kilobytes(self.sizes.0));
        page.set_backup_size(kilobytes(self.sizes.1));
        page.set_clearing_backups(self.clearing_backups);
    }

    fn refresh_dialog(&mut self, ui: &AppWindow, haves: &Haves) {
        // What was just installed leaves the plan.
        if let Open::Plan { roots, anyway, plan } = &mut self.open {
            *plan = install::plan(roots, *anyway, &self.installed, &self.catalog.index);
            if plan.github.is_empty() && plan.nexus.is_empty() && plan.enable.is_empty() && plan.unknown.is_empty() {
                self.open = Open::None;
            }
        }
        let dialog = match &self.open {
            Open::None => Dialog::None,
            Open::Detail(detail) => {
                self.refresh_detail(ui, detail, haves);
                Dialog::Detail
            }
            Open::Plan { plan, .. } => {
                self.refresh_plan(ui, plan);
                Dialog::Plan
            }
            Open::Waiting(page) => {
                let name = self.waiting.get(page).map(String::as_str).unwrap_or_default();
                ui.global::<WaitingState>().set_name(name.into());
                Dialog::Waiting
            }
            Open::ConfirmSteamClose => Dialog::Steam,
        };
        let hub = ui.global::<Hub>();
        if dialog != hub.get_dialog() {
            self.sound(if dialog == Dialog::None { Sound::Close } else { Sound::Open });
        }
        hub.set_dialog(dialog);
    }

    fn refresh_detail(&self, ui: &AppWindow, detail: &Detail, haves: &Haves) {
        let page = ui.global::<DetailState>();
        let entry = &detail.entry;
        let index = &self.catalog.index;
        let info = entry.ids.iter().find_map(|id| index.info(id)).filter(|_| entry.incompatible);
        let release = entry.ids.iter().find_map(|id| index.release(id)).map(|r| &r.dependencies);
        let needs = self.copies(entry).next().map(|m| &m.dependencies).or(release);
        let needs: Vec<String> =
            needs.into_iter().flatten().filter(|d| d.required).map(|d| self.catalog.name(&d.id)).collect();
        let (state, progress) = self.state_of(entry, haves);
        page.set_name(entry.name.as_str().into());
        page.set_author(entry.author.as_str().into());
        page.set_version(entry.version.as_str().into());
        page.set_picture(detail.picture.clone().unwrap_or_default());
        page.set_note(info.and_then(|i| i.summary.as_deref()).map(|s| capitalized(&without_links(s))).unwrap_or_default().into());
        page.set_broke_in(info.and_then(|i| i.broke_in.as_deref()).unwrap_or_default().into());
        page.set_unofficial(self.unofficial(entry).map(|(version, _)| version).unwrap_or_default().into());
        page.set_description(detail.description.as_str().into());
        page.set_loading(detail.loading);
        page.set_picture_loading(detail.picture_loading);
        page.set_requires(needs.join(", ").into());
        page.set_both(entry.both());
        page.set_github_version(entry.github_version.as_deref().unwrap_or_default().into());
        page.set_nexus_version(entry.nexus_version.as_deref().unwrap_or_default().into());
        page.set_nexus_newer(entry.nexus_is_newer());
        page.set_has_nexus(entry.nexus.is_some());
        page.set_has_github(self.github(entry).is_some());
        page.set_state(state);
        page.set_progress(progress);
    }

    fn refresh_plan(&self, ui: &AppWindow, plan: &InstallPlan) {
        let row = |kind, name: String, bytes, state| PlanRow { kind, name: name.into(), size: kilobytes(bytes), state };
        let mut rows = Vec::new();
        rows.extend(plan.github.iter().map(|r| row(PlanKind::Github, r.name.clone(), r.size, InstallState::Install)));
        let installed_name = |id: &String| mods::find(&self.installed, id).map_or_else(|| id.clone(), |m| m.name.clone());
        rows.extend(plan.enable.iter().map(|id| row(PlanKind::Enable, installed_name(id), 0, InstallState::Enable)));
        rows.extend(plan.nexus.iter().map(|d| {
            let state = self.assist_state(d.nexus).unwrap_or(InstallState::Nexus);
            row(PlanKind::Nexus, d.name.clone(), 0, state)
        }));
        rows.extend(plan.unknown.iter().map(|id| row(PlanKind::Unknown, id.clone(), 0, InstallState::Install)));
        sync(&self.models.plan, rows);
        let page = ui.global::<PlanState>();
        page.set_github(plan.github.len() as i32);
        page.set_enable(plan.enable.len() as i32);
        page.set_nexus(plan.nexus.len() as i32);
    }
}

/// Progress from the operations thread.
fn report(key: &str, percent: i32) {
    let key = key.to_owned();
    post(move |s| {
        s.jobs.insert(key, percent);
    });
}

/// Looks for awaited files once per second until there are none.
fn poll(watch: &Mutex<Watch>) {
    loop {
        thread::sleep(Duration::from_secs(1));
        let mut watch = watch.lock().unwrap();
        if watch.watcher.is_empty() {
            watch.running = false;
            return;
        }
        let downloads = watch.downloads.clone();
        let found = watch.watcher.poll(&downloads, Instant::now());
        drop(watch);
        if found.ready.is_empty() && found.expired.is_empty() {
            continue;
        }
        post(move |s| {
            for (page, file) in found.ready {
                // Cancelled in the meantime.
                if s.waiting.contains_key(&page) {
                    s.stop_waiting(page);
                    s.install_file(file, Some(page));
                }
            }
            for page in found.expired {
                s.stop_waiting(page);
            }
            s.start_queue();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_under_another_spelling_keeps_its_place_and_name() {
        let root = tempfile::tempdir().unwrap();
        let [chosen, steam, gog] = ["Chosen", "Steam", "GOG"].map(|name| root.path().join(name));
        for dir in [&chosen, &steam, &gog] {
            std::fs::create_dir(dir).unwrap();
        }
        let mut copies = Vec::new();
        assert_eq!(add_copy(&mut copies, chosen.clone()), chosen);
        for dir in [steam.clone(), root.path().join("Steam/../Chosen"), gog.clone(), steam.clone()] {
            add_copy(&mut copies, dir);
        }
        assert_eq!(copies, [chosen.clone(), steam, gog]);
        assert_eq!(add_copy(&mut copies, root.path().join("GOG/../Chosen")), chosen);
    }

    #[test]
    fn links_become_their_text() {
        assert_eq!(without_links("use [A [b]](https://x/y) or [C](#) [instead]."), "use A [b] or C [instead].");
        assert_eq!(without_links("[a"), "[a");
    }

    #[test]
    fn sync_touches_only_what_changed() {
        let model = VecModel::from(vec![1, 2, 3]);
        sync(&model, vec![1, 5]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5]);
        sync(&model, vec![1, 5, 6, 7]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5, 6, 7]);
    }

    #[test]
    fn reads_the_nexus_page_from_update_keys() {
        let key = |keys: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("m")).unwrap();
            let keys = serde_json::to_string(keys).unwrap();
            let manifest = format!(r#"{{"Name":"m","Version":"1.0","UniqueID":"m","UpdateKeys":{keys}}}"#);
            std::fs::write(dir.path().join("m/manifest.json"), manifest).unwrap();
            nexus_key(&mods::scan(dir.path()).unwrap()[0])
        };
        assert_eq!(key(&["GitHub:a/b", " nexus : 1915@sub"]), Some(1915));
        assert_eq!(key(&["Nexus:???", "Chucklefish:5"]), None);
    }
}
