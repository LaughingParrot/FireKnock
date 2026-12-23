//! Files in the user's app folder. The window and the watcher talk through them.
use crate::config::Config;
use crate::vpn::Memory;
use crate::wake::wake;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct Store {
    pub dir: PathBuf,
}

/// What the window shows. Written by the watcher only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub status: String,
    pub detail: String,
    pub profile: Option<String>,
    pub logged_in_at: Option<u64>,
    pub expires_at: Option<u64>,
    /// The connected VPN, if any.
    pub vpn: Option<String>,
    /// How to let the portal through this VPN, if it's a known one.
    pub vpn_advice: Option<String>,
    /// Whether the portal can be reached past that VPN, if known.
    pub direct: Option<bool>,
}

/// Something the user pressed about a VPN.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum VpnAction {
    CheckAgain,
    DontUse,
    Forget,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VpnRequest {
    pub action: VpnAction,
    pub vpn: String,
    pub portal: String,
}

/// Such as `3 h 12 min`.
pub fn duration(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(not(target_os = "android"))]
fn default_dir() -> Result<PathBuf, String> {
    Ok(directories::ProjectDirs::from("", "", "fortinet-auto-login").ok_or("can't find your settings folder")?.config_local_dir().to_path_buf())
}

/// The app's private folder, which only Android can name.
#[cfg(target_os = "android")]
pub static APP_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn default_dir() -> Result<PathBuf, String> {
    APP_DIR.get().cloned().ok_or("the app's folder isn't known yet".into())
}

impl Store {
    /// `FORTINET_AUTO_LOGIN_DIR` overrides the folder, which tests rely on.
    pub fn open() -> Result<Self, String> {
        let dir = match std::env::var_os("FORTINET_AUTO_LOGIN_DIR") {
            Some(d) => d.into(),
            None => default_dir()?,
        };
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self { dir })
    }

    pub fn config_path(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    pub fn config(&self) -> Result<Config, String> {
        match read(&self.config_path()) {
            Ok(text) => Config::parse(&text).map_err(|e| format!("{}: {e}", self.config_path().display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", self.config_path().display())),
        }
    }

    pub fn save_config(&self, config: &Config) -> Result<(), String> {
        config.validate()?;
        self.ask("config.toml", &config.to_text())
    }

    pub fn config_changed_at(&self) -> Option<SystemTime> {
        fs::metadata(self.config_path()).and_then(|m| m.modified()).ok()
    }

    /// Writes a file the watcher acts on.
    fn ask(&self, file: &str, text: &str) -> Result<(), String> {
        replace(&self.dir.join(file), text)?;
        wake();
        Ok(())
    }

    pub fn state(&self) -> Option<State> {
        serde_json::from_str(&read(&self.dir.join("state.json")).ok()?).ok()
    }

    pub fn save_state(&self, state: &State) -> Result<(), String> {
        replace(&self.dir.join("state.json"), &serde_json::to_string_pretty(state).map_err(|e| e.to_string())?)
    }

    pub fn memory(&self) -> Memory {
        read(&self.dir.join("vpn.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save_memory(&self, memory: &Memory) -> Result<(), String> {
        replace(&self.dir.join("vpn.json"), &serde_json::to_string_pretty(memory).map_err(|e| e.to_string())?)
    }

    pub fn request_vpn(&self, request: &VpnRequest) -> Result<(), String> {
        self.ask("vpn-request", &serde_json::to_string(request).map_err(|e| e.to_string())?)
    }

    pub fn take_vpn_request(&self) -> Option<VpnRequest> {
        let path = self.dir.join("vpn-request");
        let text = fs::read(&path).ok()?;
        fs::remove_file(path).ok()?;
        serde_json::from_slice(&text).ok()
    }

    /// Asks a running watcher to log in now.
    pub fn request_login(&self) -> Result<(), String> {
        self.ask("login-now", "")
    }

    pub fn take_login_request(&self) -> bool {
        fs::remove_file(self.dir.join("login-now")).is_ok()
    }

    /// While paused, the watcher neither checks nor logs in.
    pub fn set_paused(&self, paused: bool) -> Result<(), String> {
        if paused {
            return self.ask("paused", "");
        }
        match fs::remove_file(self.dir.join("paused")) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
            _ => {
                wake();
                Ok(())
            }
        }
    }

    pub fn paused(&self) -> bool {
        self.dir.join("paused").exists()
    }

    /// Asks a running watcher to end.
    pub fn request_stop(&self) -> Result<(), String> {
        self.ask("stop", "")
    }

    pub fn take_stop_request(&self) -> bool {
        fs::remove_file(self.dir.join("stop")).is_ok()
    }

    /// The lock is free only when no watcher is running.
    pub fn watcher_running(&self) -> bool {
        matches!(self.lock(), Ok(None))
    }

    /// The last lines of the log, newest first, each with its time.
    pub fn recent_log(&self, count: usize) -> Vec<(u64, String)> {
        let bytes = fs::read(self.dir.join("watcher.log")).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        text.lines().rev().take(count).filter_map(|l| l.split_once(' ').and_then(|(t, m)| Some((t.parse().ok()?, m.to_string())))).collect()
    }

    /// Held for as long as the watcher runs. `None` if another copy holds it.
    pub fn lock(&self) -> Result<Option<File>, String> {
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("watcher.lock")).map_err(|e| e.to_string())?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.to_string()),
        }
    }

    /// Adds a line to the log, keeping one older file so it can't grow forever.
    pub fn log(&self, line: &str) {
        let path = self.dir.join("watcher.log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = fs::rename(&path, self.dir.join("watcher.old.log"));
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            // One write for one line, because the window also adds lines on Android.
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let _ = f.write_all(format!("{} {line}\n", now()).as_bytes());
        }
    }
}

/// While another program saves, Windows can say for an instant that the file
/// doesn't exist. Believing that would lose every network at the next save.
fn read(path: &Path) -> std::io::Result<String> {
    let mut text = fs::read_to_string(path);
    for _ in 0..10 {
        if !matches!(&text, Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
        text = fs::read_to_string(path);
    }
    text
}

/// Swaps in a complete new file, so a reader never sees half of one. The window,
/// the watcher and commands can save at once, so each uses its own temporary file.
fn replace(path: &Path, text: &str) -> Result<(), String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let part = path.with_extension(format!("{}-{}.part", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let mut result = fs::write(&part, text);
    if result.is_ok() {
        // Windows refuses for an instant while another program swaps the same file.
        for wait in [1, 5, 20, 50, 100, 0] {
            result = fs::rename(&part, path);
            if !matches!(&result, Err(e) if e.kind() == ErrorKind::PermissionDenied) {
                break;
            }
            std::thread::sleep(Duration::from_millis(wait));
        }
    }
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result.map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store { dir: folder.path().to_path_buf() };
        (folder, store)
    }

    #[test]
    fn a_first_run_has_defaults() {
        let (_f, s) = store();
        assert_eq!(s.config().unwrap(), Config::default());
        assert_eq!((s.state(), s.memory(), s.config_changed_at()), (None, Memory::default(), None));
        assert!(s.recent_log(10).is_empty() && !s.paused() && !s.watcher_running());
        assert!(!s.take_login_request() && !s.take_stop_request() && s.take_vpn_request().is_none());
    }

    #[test]
    fn requests_are_taken_once() {
        let (_f, s) = store();
        s.request_login().unwrap();
        s.request_login().unwrap();
        assert!(s.take_login_request() && !s.take_login_request());
        let r = VpnRequest { action: VpnAction::Forget, vpn: "WARP \"é\"".into(), portal: "https://fw".into() };
        s.request_vpn(&r).unwrap();
        assert_eq!((s.take_vpn_request(), s.take_vpn_request()), (Some(r), None));
        s.set_paused(true).unwrap();
        s.set_paused(true).unwrap();
        assert!(s.paused());
        s.set_paused(false).unwrap();
        s.set_paused(false).unwrap();
        assert!(!s.paused());
    }

    #[test]
    fn damaged_files_are_survived() {
        let (_f, s) = store();
        for junk in [&b""[..], b"{", b"null", b"[1]", b"\xff\xfe\x00", b"{\"status\":5}"] {
            for file in ["state.json", "vpn.json", "vpn-request", "watcher.log"] {
                fs::write(s.dir.join(file), junk).unwrap();
            }
            assert_eq!(s.memory(), Memory::default());
            assert!(s.state().is_none() && s.take_vpn_request().is_none());
            assert!(!s.dir.join("vpn-request").exists(), "a broken request stays forever");
            let _ = s.recent_log(5);
        }
        fs::write(s.config_path(), b"\xff\xfe").unwrap();
        assert!(s.config().is_err());
        // Settings that can't be read must never be replaced by defaults.
        fs::remove_file(s.config_path()).unwrap();
        fs::create_dir(s.config_path()).unwrap();
        assert!(s.config().is_err() && s.save_config(&Config::default()).is_err());
    }

    #[test]
    fn invalid_settings_are_not_saved() {
        let (_f, s) = store();
        s.save_config(&Config::default()).unwrap();
        let mut bad = Config::default();
        bad.profiles.push(Profile::new("", "https://fw", "u"));
        assert!(s.save_config(&bad).is_err());
        assert_eq!(s.config().unwrap(), Config::default());
    }

    #[test]
    fn the_log_shows_one_line_for_each_event() {
        let (_f, s) = store();
        s.log("first");
        // TOML mistakes are explained over several lines, some starting with a number.
        s.log(&format!("kept the previous settings: {}", Config::parse("a = 1\nchek = 2").unwrap_err()));
        s.log("last");
        let log = s.recent_log(10);
        assert_eq!(log.len(), 3, "{log:?}");
        assert!(log[0].1 == "last" && log[2].1 == "first" && log[1].1.contains("previous settings"));
        assert!(log.iter().all(|(t, _)| now() - t < 60), "{log:?}");
        assert_eq!(s.recent_log(1).len(), 1);
    }

    #[test]
    fn a_damaged_line_does_not_hide_the_log() {
        let (_f, s) = store();
        fs::write(s.dir.join("watcher.log"), b"5 \xff broken\nno time\n\n").unwrap();
        s.log("fine");
        assert_eq!(s.recent_log(10)[0].1, "fine");
    }

    #[test]
    fn the_log_cannot_grow_forever() {
        let (_f, s) = store();
        let line = "x".repeat(10_000);
        for _ in 0..80 {
            s.log(&line);
        }
        let size: u64 = fs::read_dir(&s.dir).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
        assert!(size < 700_000, "{size}");
        assert!(!s.recent_log(1).is_empty());
    }

    #[test]
    fn one_lock_at_a_time() {
        let (_f, s) = store();
        let lock = s.lock().unwrap().unwrap();
        assert!(s.watcher_running() && s.lock().unwrap().is_none());
        drop(lock);
        assert!(!s.watcher_running() && s.lock().unwrap().is_some());
    }

    /// The window, the watcher and commands use these files at the same time.
    #[test]
    fn readers_never_see_half_a_file() {
        let (_f, s) = store();
        let config = |n: usize| Config { profiles: (0..n).map(|i| Profile::new(&format!("N{i}"), "https://fw", "u")).collect(), ..Config::default() };
        s.save_config(&config(1)).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(3);
        let failed = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|t| {
            for w in 0..3 {
                let (s, failed) = (&s, &failed);
                t.spawn(move || {
                    let mut i = w;
                    while std::time::Instant::now() < end {
                        i += 1;
                        if let Err(e) = s.save_config(&config(1 + i % 40)) {
                            failed.lock().unwrap().push(format!("write: {e}"));
                        }
                    }
                });
                t.spawn(move || {
                    while std::time::Instant::now() < end {
                        match s.config() {
                            Ok(c) if !c.profiles.is_empty() => {}
                            Ok(_) => failed.lock().unwrap().push("read: no networks".into()),
                            Err(e) => failed.lock().unwrap().push(format!("read: {e}")),
                        }
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap();
        assert!(failed.is_empty(), "{} failures, such as {:?}", failed.len(), &failed[..failed.len().min(3)]);
        let left: Vec<_> = fs::read_dir(&s.dir).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left, ["config.toml"], "temporary files were left behind");
    }

    #[test]
    fn writes_durations() {
        for (seconds, text) in [(0, "0 min"), (59, "0 min"), (60, "1 min"), (3599, "59 min"), (3600, "1 h"), (3660, "1 h 1 min"), (90_000, "25 h")] {
            assert_eq!(duration(seconds), text);
        }
        let _ = duration(u64::MAX);
    }
}
