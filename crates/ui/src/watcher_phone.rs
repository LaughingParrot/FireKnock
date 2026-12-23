//! On Android the watcher is a service of the same app, so there is no other
//! program to run.
use fireknock_core::store::Store;
use fireknock_watcher::commands;
use std::sync::OnceLock;

/// Starts the service. Set by the app.
pub static START: OnceLock<fn() -> Result<(), String>> = OnceLock::new();

/// Opens a page in the user's browser. Set by the app.
pub static OPEN: OnceLock<fn(&str) -> Result<(), String>> = OnceLock::new();
/// Matches Android's own bars to a dark or light window. Set by the app.
pub static BARS: OnceLock<fn(bool)> = OnceLock::new();

pub fn open_link(link: &str) -> Result<(), String> {
    OPEN.get().ok_or("the app isn't ready yet")?(link)
}

pub fn color_bars(dark: bool) {
    static LAST: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if *last != Some(dark)
        && let Some(f) = BARS.get()
    {
        f(dark);
        *last = Some(dark);
    }
}

pub fn start() -> Result<(), String> {
    START.get().ok_or("the app isn't ready yet")?()
}

pub fn set_password(name: &str, password: &str) -> Result<(), String> {
    commands::set_password(&Store::open()?, name, password)
}

pub fn forget(portal: &str, username: &str) -> Result<(), String> {
    commands::forget(&Store::open()?, portal, username)
}

pub fn remove(name: &str) -> Result<(), String> {
    commands::remove(&Store::open()?, name)
}

pub fn login(name: &str) -> Result<(i32, String), String> {
    commands::login(&Store::open()?, name).map(|(code, text)| (code.into(), text))
}

/// The app looks for this file when the phone starts.
fn marker() -> Result<std::path::PathBuf, String> {
    Ok(Store::open()?.dir.join("autostart"))
}

pub fn autostart() -> bool {
    marker().is_ok_and(|m| m.exists())
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let marker = marker()?;
    match if on { std::fs::write(marker, "") } else { std::fs::remove_file(marker) } {
        Err(e) if on || e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

pub fn old_version_starts() -> bool {
    false
}
