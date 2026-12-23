//! The window. It edits settings and shows what the watcher is doing. Checks,
//! logins and passwords belong to the watcher program.
pub mod forms;
#[cfg(windows)]
pub mod installer;
mod look;
mod pages;
pub mod palette;
#[cfg(not(target_os = "android"))]
pub mod tray;
#[cfg(not(target_os = "android"))]
mod watcher;
#[cfg(target_os = "android")]
#[path = "watcher_phone.rs"]
pub mod watcher;

slint::include_modules!();

pub use look::put_colors;
pub use pages::connect;

use fireknock_core::config::Profile;
use fireknock_core::crash;
use fireknock_core::log::Part;
use fireknock_core::store::Store;
#[cfg(target_os = "android")]
use slint::ComponentHandle;

const SHOW: &str = "show-window";
const PROGRAM: &str = "window";

pub fn preset() -> Profile {
    toml::from_str(include_str!("../../../presets/bits-pilani.toml")).expect("the preset is tested")
}

/// Starts the watcher and shows only the tray icon. Used when the user signs in.
#[cfg(not(target_os = "android"))]
pub fn start_in_background() -> Result<(), String> {
    watcher::start()?;
    let store = Store::open()?;
    crash::catch(&store.dir, PROGRAM);
    open(&store, false)
}

/// Opens the window. If that fails, the user finds out through the watcher.
pub fn run() -> Result<(), String> {
    let store = Store::open()?;
    crash::catch(&store.dir, PROGRAM);
    open(&store, true)
        .inspect_err(|e| crash::problem(&store.dir, PROGRAM, Part::Window, &format!("couldn't open the window: {e}")))
}

#[cfg(target_os = "android")]
fn open(store: &Store, _: bool) -> Result<(), String> {
    let _session = crash::Session::start(&store.dir, PROGRAM);
    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    revive(store);
    let _timer = connect(&ui, store.clone());
    // Android watches for freezes itself, and stops hidden windows.
    ui.run().map_err(|e| e.to_string())?;
    store.info(Part::Window, "closed");
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn open(store: &Store, with_window: bool) -> Result<(), String> {
    let lock = std::fs::File::create(store.dir.join("window.lock")).map_err(|e| e.to_string())?;
    if lock.try_lock().is_err() {
        // Bring the open window forward instead.
        return if with_window { std::fs::write(store.dir.join(SHOW), "").map_err(|e| e.to_string()) } else { Ok(()) };
    }
    let _session = crash::Session::start(&store.dir, PROGRAM);
    if with_window {
        revive(store);
    }
    tray::run(store, with_window)
}

/// The watcher may have crashed, or an update may have ended it.
fn revive(store: &Store) {
    if store.agreed()
        && watcher::autostart()
        && !store.watcher_running()
        && store.config().is_ok_and(|c| !c.profiles.is_empty())
    {
        let _ = watcher::start(); // if this fails, the window shows that it's off
    }
}
