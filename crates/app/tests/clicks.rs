use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use slint::{
    ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, VecModel,
    platform::{
        Platform, PointerEventButton, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        update_timers_and_animations,
    },
};
use stardew_mod_manager::{AppWindow, ExploreState, Hub, ModRow, Sound};

struct Headless(Rc<MinimalSoftwareWindow>, Rc<Cell<Duration>>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.1.get()
    }
}

struct App {
    ui: AppWindow,
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
}

impl App {
    fn open() -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clock = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Headless(window.clone(), clock.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        window.set_size(PhysicalSize::new(1280, 800));
        ui.show().unwrap();
        Self { ui, window, clock }
    }

    fn click(&self, x: f32, y: f32) {
        let position = LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerMoved { position });
        for event in [
            WindowEvent::PointerPressed { position, button: PointerEventButton::Left },
            WindowEvent::PointerReleased { position, button: PointerEventButton::Left },
        ] {
            self.window.dispatch_event(event);
        }
    }

    fn wait(&self, time: Duration) {
        self.clock.set(self.clock.get() + time);
        update_timers_and_animations();
    }
}

#[test]
fn a_button_that_opens_a_window_sounds_once_and_rests_until_it_shows() {
    let app = App::open();
    let hub = app.ui.global::<Hub>();
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    hub.on_sound(move |sound| log.borrow_mut().push(format!("{sound:?}")));
    let log = events.clone();
    hub.on_play(move || log.borrow_mut().push("play".to_owned()));
    let click_play = || app.click(1200., 72.);
    let wait = |time| app.wait(time);
    let click = format!("{:?}", Sound::Click);

    click_play();
    wait(Duration::from_millis(500));
    click_play();
    assert_eq!(*events.borrow(), [click.as_str(), "play"]);

    wait(Duration::from_secs(2));
    click_play();
    assert_eq!(*events.borrow(), [click.as_str(), "play", &click, "play"]);

    // A download in its place takes no click at all.
    wait(Duration::from_secs(3));
    hub.set_smapi_progress(10);
    click_play();
    assert_eq!(events.borrow().len(), 4);
}

#[test]
fn rows_of_the_query_before_and_those_under_the_notice_take_no_click() {
    let app = App::open();
    let explore = app.ui.global::<ExploreState>();
    explore.set_rows(ModelRc::new(VecModel::from(vec![ModRow::default(); 5])));
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    explore.on_open(move |i| log.borrow_mut().push(("open", i)));
    let log = events.clone();
    explore.on_act(move |i| log.borrow_mut().push(("act", i)));
    let (first, its_button, last) = ((760., 250.), (1120., 250.), (760., 696.));
    let click_all = || {
        for (x, y) in [first, its_button, last] {
            app.click(x, y);
            app.wait(Duration::from_secs(1));
        }
        events.take()
    };

    assert_eq!(click_all(), [("open", 0), ("act", 0), ("open", 4)]);
    explore.set_loading(true);
    assert_eq!(click_all(), []);
    explore.set_loading(false);
    explore.set_loading_more(true);
    assert_eq!(click_all(), [("open", 0), ("act", 0)], "the notice covers the last row");
}
