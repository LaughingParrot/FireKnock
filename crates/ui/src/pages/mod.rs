//! What the window shows and does, one module for each page.

/// Gives a button's action its own handles to the window and the store.
macro_rules! on {
    ($window:ident, $data:ident, $event:ident, |$ui:ident, $store:ident $(, $arg:ident)*| $body:expr) => {{
        let (weak, $store) = ($window.as_weak(), $data.clone());
        $window.$event(move |$($arg),*| {
            let Some($ui) = weak.upgrade() else { return };
            $body
        });
    }};
}

mod networks;
mod reports;
mod settings;
mod setup;
mod status;

use crate::{AppWindow, SHOW, Tab, forms, look, watcher};
use fireknock_core::log::{self, Level, Part};
use fireknock_core::store::{Store, now};
use fireknock_core::{crash, health};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use std::time::Duration;
use url::Url;

/// Connects every button. Keep the returned timer for as long as the window is open.
pub fn connect(window: &AppWindow, store: Store) -> Timer {
    let config = store.config().unwrap_or_default();
    window.set_phone(cfg!(target_os = "android"));
    window.set_version(env!("CARGO_PKG_VERSION").into());
    window.set_system_colors(config.system_colors);
    window.set_check_website(
        Url::parse(&config.check.url).ok().and_then(|u| u.host_str().map(Into::into)).unwrap_or_default(),
    );
    if !cfg!(target_os = "android") {
        // Only this computer's own apps can open them on a phone.
        window.set_log_folder(store.dir.display().to_string().into());
    }
    look::start(window, config.theme);

    let data = &store;
    on!(window, data, on_open_tab, |ui, store, tab| open_tab(&ui, &store, tab));
    for connect in [status::connect, networks::connect, settings::connect, reports::connect, setup::connect] {
        connect(window, data);
    }

    background(window, watcher::old_version_starts, |ui, starts| ui.set_old_version(starts));
    if store.agreed() {
        first_page(window, &store)
    } else {
        window.set_tab(Tab::Welcome)
    }
    let (weak, timer) = (window.as_weak(), Timer::default());
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, &store);
        }
    });
    timer
}

/// Shows an error on the current page, or runs `then`.
fn show_result<T>(ui: &AppWindow, result: Result<T, String>, then: impl FnOnce(T)) {
    match result {
        Ok(v) => {
            ui.set_error("".into());
            then(v);
        }
        Err(e) => {
            log::note(Level::Warn, Part::Window, &format!("shown to the user: {e}"));
            ui.set_error(e.into());
        }
    }
}

/// Puts a list in the window only if it changed. Redrawing the same list would
/// take the focus off its buttons.
fn put<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.iter().collect::<Vec<_>>() != new {
        set(ModelRc::new(VecModel::from(new)));
    }
}

/// Runs slow work away from the window, then `then` back in it.
fn background<T: Send + 'static>(
    ui: &AppWindow,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(AppWindow, T) + Send + 'static,
) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = work();
        let _ = weak.upgrade_in_event_loop(move |ui| then(ui, result));
    });
}

fn refresh(ui: &AppWindow, store: &Store) {
    crash::beat("showing the window");
    look::paint(ui); // the system's colours can change
    if std::fs::remove_file(store.dir.join(SHOW)).is_ok() {
        ui.window().set_minimized(false);
        let _ = ui.show();
    }
    // The file can break, and be repaired, while the window is open.
    let ours = ui.get_error().contains(&store.config_path().display().to_string());
    let settings = store.config();
    let broken = settings.as_ref().err().cloned();
    put(ui.get_reports(), forms::reports(&reports::waiting(store, &settings), now()), |m| ui.set_reports(m));
    let (tab, config) = (ui.get_tab(), settings.as_ref().cloned().unwrap_or_default());
    match settings {
        // This page shows only its own errors.
        _ if tab == Tab::Erase => {}
        Err(e) if !matches!(tab, Tab::Setup | Tab::Welcome) => ui.set_error(e.into()),
        Ok(_) if ours => ui.set_error("".into()),
        _ => {}
    }
    // The side bar shows the status next to every page.
    if !matches!(tab, Tab::Setup | Tab::Welcome) {
        ui.set_status(forms::status(
            &config,
            store.state().as_ref(),
            &store.memory(),
            store.watcher_running(),
            store.paused(),
            now(),
        ));
    }
    match tab {
        Tab::Networks => put(ui.get_vpns(), forms::vpns(&config, &store.memory()), |m| ui.set_vpns(m)),
        Tab::Activity => {
            put(
                ui.get_health(),
                forms::health(&health::load(&store.dir), store.watcher_running(), broken.as_deref(), now()),
                |m| ui.set_health(m),
            );
            put(ui.get_log(), forms::log(log::recent(&store.dir, 1000), ui.get_only_problems(), now()), |m| {
                ui.set_log(m)
            });
        }
        _ => {}
    }
}

fn open_tab(ui: &AppWindow, store: &Store, tab: Tab) {
    ui.set_saved("".into());
    ui.set_password("".into());
    ui.set_advanced(false);
    ui.set_tab(tab);
    show_result(ui, store.config(), |c| {
        networks::show(ui, &c);
        if tab == Tab::Settings {
            ui.set_settings(forms::settings(&c));
            ui.set_autostart(watcher::autostart());
        }
    });
    refresh(ui, store);
}

fn first_page(ui: &AppWindow, store: &Store) {
    match store.config() {
        Ok(c) if c.profiles.is_empty() => setup::open(ui),
        _ => open_tab(ui, store, Tab::Status),
    }
}
