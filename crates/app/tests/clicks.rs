use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use slint::{
    ComponentHandle, LogicalPosition, PhysicalSize,
    platform::{
        Platform, PointerEventButton, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        update_timers_and_animations,
    },
};
use stardew_mod_hub::{AppWindow, Hub, Sound};

struct Headless(Rc<MinimalSoftwareWindow>, Rc<Cell<Duration>>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.1.get()
    }
}

#[test]
fn a_button_that_opens_a_window_sounds_once_and_rests_until_it_shows() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(Headless(window.clone(), clock.clone()))).unwrap();
    let ui = AppWindow::new().unwrap();
    let hub = ui.global::<Hub>();
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    hub.on_sound(move |sound| log.borrow_mut().push(format!("{sound:?}")));
    let log = events.clone();
    hub.on_play(move || log.borrow_mut().push("play".to_owned()));
    window.set_size(PhysicalSize::new(1280, 800));
    ui.show().unwrap();

    let click_play = || {
        let position = LogicalPosition::new(1200., 72.);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        for event in [
            WindowEvent::PointerPressed { position, button: PointerEventButton::Left },
            WindowEvent::PointerReleased { position, button: PointerEventButton::Left },
        ] {
            window.dispatch_event(event);
        }
    };
    let wait = |time| {
        clock.set(clock.get() + time);
        update_timers_and_animations();
    };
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
