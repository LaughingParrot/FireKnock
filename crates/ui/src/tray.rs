//! Keeps the app in the system tray while automatic login runs. The window is
//! made when it's opened and dropped when it's closed, to use little memory.
use crate::{AppWindow, PROGRAM, SHOW, StatusView, Tray, connect, forms, watcher};
use fireknock_core::crash;
use fireknock_core::log::{self, Level, Part};
use fireknock_core::store::{Store, now};
use slint::winit_030::WinitWindowAccessor;
use slint::{CloseRequestResponse, ComponentHandle, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct App {
    store: Store,
    window: RefCell<Option<(AppWindow, Timer)>>,
    tray: RefCell<Option<Tray>>,
    /// Without a tray, closing the window ends the program.
    no_tray: Cell<bool>,
}

/// Runs until the user quits, or closes the window while nothing else runs.
pub fn run(store: &Store, with_window: bool) -> Result<(), String> {
    let app = Rc::new(App {
        store: store.clone(),
        window: RefCell::default(),
        tray: RefCell::default(),
        no_tray: Cell::new(false),
    });
    crash::rest(true);
    app.show_tray();
    if with_window || app.tray.borrow().is_none() {
        app.show_window()?;
    }
    let timer = Timer::default();
    let (a, seconds) = (app.clone(), Cell::new(0u32));
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        if std::fs::remove_file(a.store.dir.join(SHOW)).is_ok() {
            a.try_show_window();
        }
        seconds.set(seconds.get().wrapping_add(1));
        if seconds.get() % 2 == 0 {
            a.show_tray();
        }
    });
    crash::watch_for_freezes(PROGRAM, Duration::from_secs(60));
    slint::run_event_loop_until_quit().map_err(|e| e.to_string())
}

/// Such as "Online, 3 h 20 min until the next login is expected".
pub fn summary(v: &StatusView) -> String {
    if !v.problem.is_empty() {
        v.problem.to_string()
    } else if v.left >= 0.0 {
        format!("{}, {} {}", v.line, v.big, v.caption)
    } else {
        v.line.to_string()
    }
}

impl App {
    /// Shows the icon once the user has agreed to the app, and updates it.
    fn show_tray(self: &Rc<Self>) {
        if self.no_tray.get() {
            return;
        }
        if !self.store.agreed() {
            // Also after everything was deleted.
            self.tray.take();
            return;
        }
        if self.tray.borrow().is_none() {
            match self.make_tray() {
                Ok(t) => drop(self.tray.replace(Some(t))),
                Err(e) => {
                    self.no_tray.set(true);
                    return log::note(Level::Warn, Part::Window, &format!("no tray icon: {e}"));
                }
            }
        }
        let tray = self.tray.borrow();
        let Some(t) = tray.as_ref() else { return };
        let (running, paused) = (self.store.watcher_running(), self.store.paused());
        let v = forms::status(
            &self.store.config().unwrap_or_default(),
            self.store.state().as_ref(),
            &self.store.memory(),
            running,
            paused,
            now(),
        );
        t.set_running(running);
        t.set_paused(paused);
        t.set_status(summary(&v).into());
    }

    fn make_tray(self: &Rc<Self>) -> Result<Tray, slint::PlatformError> {
        let t = Tray::new()?;
        let a = self.clone();
        t.on_open(move || a.try_show_window());
        let a = self.clone();
        t.on_login_now(move || a.act("log in", a.store.request_login()));
        let a = self.clone();
        t.on_set_paused(move |on| a.act("pause or resume", a.store.set_paused(on)));
        let a = self.clone();
        t.on_start(move || a.act("start", a.store.set_paused(false).and_then(|()| watcher::start())));
        let a = self.clone();
        t.on_quit(move || {
            if a.store.watcher_running() {
                let _ = a.store.request_stop();
            }
            a.store.info(Part::Window, "quit from the tray");
            let _ = slint::quit_event_loop();
        });
        t.show()?;
        Ok(t)
    }

    /// The menu can't show an error, so the window does.
    fn act(self: &Rc<Self>, what: &str, result: Result<(), String>) {
        if let Err(e) = result {
            log::note(Level::Warn, Part::Window, &format!("couldn't {what} from the tray: {e}"));
            self.try_show_window();
            if let Some((ui, _)) = &*self.window.borrow() {
                ui.set_error(e.into());
            }
        }
        self.show_tray();
    }

    fn try_show_window(self: &Rc<Self>) {
        if let Err(e) = self.show_window() {
            crash::problem(&self.store.dir, PROGRAM, Part::Window, &format!("couldn't open the window: {e}"));
        }
    }

    fn show_window(self: &Rc<Self>) -> Result<(), String> {
        crash::rest(false);
        if self.window.borrow().is_none() {
            let ui = AppWindow::new().map_err(|e| e.to_string())?;
            let timer = connect(&ui, self.store.clone());
            let a = self.clone();
            ui.window().on_close_requested(move || {
                a.closed();
                CloseRequestResponse::HideWindow
            });
            self.window.replace(Some((ui, timer)));
        }
        let window = self.window.borrow();
        let Some((ui, _)) = window.as_ref() else { return Ok(()) };
        ui.window().set_minimized(false);
        ui.show().map_err(|e| e.to_string())?;
        ui.window().with_winit_window(|w| w.focus_window());
        Ok(())
    }

    fn closed(self: &Rc<Self>) {
        self.show_tray();
        if self.tray.borrow().is_none() || !self.store.watcher_running() {
            self.store.info(Part::Window, "closed");
            let _ = slint::quit_event_loop();
            return;
        }
        self.store.info(Part::Window, "closed, and still in the tray");
        crash::rest(true);
        // The window can't be dropped while it's closing.
        let a = self.clone();
        Timer::single_shot(Duration::ZERO, move || {
            let old = a.window.borrow_mut().take_if(|(ui, _)| !ui.window().is_visible());
            drop(old);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_says_what_the_window_would() {
        let online = StatusView {
            line: "Online".into(),
            big: "3 h 20 min".into(),
            caption: "until the next login is expected".into(),
            left: 0.8,
            ..Default::default()
        };
        assert_eq!(summary(&online), "Online, 3 h 20 min until the next login is expected");
        let unknown = StatusView {
            line: "Online".into(),
            big: "Online".into(),
            caption: "The next login time isn't known yet.".into(),
            left: -1.0,
            ..Default::default()
        };
        assert_eq!(summary(&unknown), "Online");
        let wrong = StatusView {
            line: "Needs your attention".into(),
            problem: "Enter your password".into(),
            left: -1.0,
            ..Default::default()
        };
        assert_eq!(summary(&wrong), "Enter your password");
    }
}
