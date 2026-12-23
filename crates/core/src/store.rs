//! Files in the user's app folder. The window and the watcher talk through them.
use crate::config::Config;
use crate::log::{self, Level, Part};
use crate::vpn::Memory;
use crate::wake::wake;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Everything the programs write next to the logs and crash files.
const OWN_FILES: [&str; 16] = [
    "agreed",
    "config.lock",
    "config.toml",
    "health.json",
    "login-now",
    "paused",
    "reports.json",
    "running-watcher",
    "running-window",
    "show-window",
    "state.json",
    "stop",
    "vpn-request",
    "vpn.json",
    "watcher.lock",
    "window.lock",
];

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

/// Windows installs the app in `FireKnock` next to this folder and ignores case, so
/// there the settings need another name.
#[cfg(not(target_os = "android"))]
const FOLDER: &str = if cfg!(windows) { "fireknock-data" } else { "fireknock" };

#[cfg(not(target_os = "android"))]
fn default_dir() -> Result<PathBuf, String> {
    Ok(directories::ProjectDirs::from("", "", FOLDER)
        .ok_or("can't find your settings folder")?
        .config_local_dir()
        .to_path_buf())
}

/// The app's private folder, which only Android can name.
#[cfg(target_os = "android")]
pub static APP_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn default_dir() -> Result<PathBuf, String> {
    APP_DIR.get().cloned().ok_or("the app's folder isn't known yet".into())
}

impl Store {
    /// `FIREKNOCK_DIR` overrides the folder, which tests rely on.
    pub fn open() -> Result<Self, String> {
        let dir = match std::env::var_os("FIREKNOCK_DIR") {
            Some(d) => d.into(),
            None => default_dir()?,
        };
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // Other accounts on this computer have no business with usernames and logs.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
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

    /// Replaces every setting. To change some of them, use [`Store::change`].
    pub fn save_config(&self, config: &Config) -> Result<(), String> {
        config.validate()?;
        swap(&self.config_path(), &config.to_text(), true)?;
        wake();
        Ok(())
    }

    /// Reads the settings, lets `edit` change them, and saves them. No other program can
    /// save in between, so no change is lost. If `edit` fails, nothing is saved.
    pub fn change<T>(&self, edit: impl FnOnce(&mut Config) -> Result<T, String>) -> Result<T, String> {
        let lock = File::create(self.dir.join("config.lock")).map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let mut config = self.config()?;
        let result = edit(&mut config)?;
        self.save_config(&config)?;
        Ok(result)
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

    /// Whether the user has read what the app sends, and agreed.
    pub fn agreed(&self) -> bool {
        self.dir.join("agreed").exists()
    }

    pub fn set_agreed(&self) -> Result<(), String> {
        replace(&self.dir.join("agreed"), &log::stamp(now()))
    }

    /// Asks a running watcher to end.
    pub fn request_stop(&self) -> Result<(), String> {
        self.ask("stop", "")
    }

    pub fn take_stop_request(&self) -> bool {
        fs::remove_file(self.dir.join("stop")).is_ok()
    }

    /// Deletes the app's own files, and its folder if nothing else is in it.
    /// `FIREKNOCK_DIR` can name any folder, so other files must stay.
    pub fn erase(&self) -> Result<(), String> {
        let mut problem = Ok(());
        let mut check = |what: &Path, result: std::io::Result<()>| match result {
            Err(e) if e.kind() != ErrorKind::NotFound => problem = Err(format!("{}: {e}", what.display())),
            _ => {}
        };
        let crashes = self.dir.join(crate::crash::FOLDER);
        check(&crashes, fs::remove_dir_all(&crashes));
        for file in fs::read_dir(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if OWN_FILES.contains(&&*name) || log::is_log(&name) || name.ends_with(".part") {
                check(&file.path(), fs::remove_file(file.path()));
            }
        }
        // Windows has one more folder around it.
        if fs::remove_dir(&self.dir).is_ok()
            && cfg!(windows)
            && let Some(outer) = self.dir.parent().filter(|p| p.ends_with("fireknock-data"))
        {
            let _ = fs::remove_dir(outer);
        }
        problem
    }

    /// The lock is free only when no watcher is running.
    pub fn watcher_running(&self) -> bool {
        matches!(self.lock(), Ok(None))
    }

    /// Held for as long as the watcher runs. `None` if another copy holds it.
    pub fn lock(&self) -> Result<Option<File>, String> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("watcher.lock"))
            .map_err(|e| e.to_string())?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.to_string()),
        }
    }

    pub fn info(&self, part: Part, text: &str) {
        log::write(&self.dir, Level::Info, part, text);
    }

    pub fn warn(&self, part: Part, text: &str) {
        log::write(&self.dir, Level::Warn, part, text);
    }

    pub fn error(&self, part: Part, text: &str) {
        log::write(&self.dir, Level::Error, part, text);
    }
}

/// While another program saves, Windows can say for an instant that the file
/// doesn't exist. Believing that would lose every network at the next save.
pub(crate) fn read(path: &Path) -> std::io::Result<String> {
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
pub(crate) fn replace(path: &Path, text: &str) -> Result<(), String> {
    swap(path, text, false)
}

/// `lasting` waits until the disk has the file, so it survives a power cut. That takes
/// time, so it's only for what the user would miss.
fn swap(path: &Path, text: &str, lasting: bool) -> Result<(), String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let part = path.with_extension(format!("{}-{}.part", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let mut result = File::create(&part).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        if lasting { f.sync_all() } else { Ok(()) }
    });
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
    #[cfg(windows)]
    fn settings_stay_out_of_the_installed_app() {
        let dir = default_dir().unwrap().to_string_lossy().to_lowercase();
        assert!(!dir.contains("\\fireknock\\") && !dir.ends_with("\\fireknock"), "{dir}");
    }

    #[test]
    fn erasing_leaves_other_files_alone() {
        let folder = tempfile::tempdir().unwrap();
        let s = Store { dir: folder.path().join("app") };
        let fill = || {
            fs::create_dir_all(s.dir.join(crate::crash::FOLDER)).unwrap();
            fs::write(s.dir.join(crate::crash::FOLDER).join("1.txt"), "").unwrap();
            for name in OWN_FILES.iter().chain(&["app.log", "app.1.log", "config.7-0.part"]) {
                fs::write(s.dir.join(name), "").unwrap();
            }
        };
        fill();
        s.erase().unwrap();
        assert!(!s.dir.exists(), "{:?}", fs::read_dir(&s.dir).map(|f| f.flatten().collect::<Vec<_>>()));
        assert!(s.erase().is_err(), "there is no folder to erase");
        fill();
        fs::write(s.dir.join("thesis.docx"), "mine").unwrap();
        fs::create_dir(s.dir.join("photos")).unwrap();
        s.erase().unwrap();
        let mut left: Vec<_> = fs::read_dir(&s.dir).unwrap().map(|f| f.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["photos", "thesis.docx"]);
    }

    #[test]
    fn a_first_run_has_defaults() {
        let (_f, s) = store();
        assert_eq!(s.config().unwrap(), Config::default());
        assert_eq!((s.state(), s.memory(), s.config_changed_at()), (None, Memory::default(), None));
        assert!(!s.paused() && !s.watcher_running());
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
            for file in ["state.json", "vpn.json", "vpn-request"] {
                fs::write(s.dir.join(file), junk).unwrap();
            }
            assert_eq!(s.memory(), Memory::default());
            assert!(s.state().is_none() && s.take_vpn_request().is_none());
            assert!(!s.dir.join("vpn-request").exists(), "a broken request stays forever");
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

    /// The window and commands can change different settings at the same moment.
    #[test]
    fn no_change_is_lost() {
        let (_f, s) = store();
        std::thread::scope(|t| {
            for w in 0..6 {
                let s = &s;
                t.spawn(move || {
                    for i in 0..10 {
                        let p = Profile::new(&format!("N{w}-{i}"), "https://fw", "u");
                        s.change(|c| {
                            c.profiles.push(p);
                            Ok(())
                        })
                        .unwrap();
                    }
                });
            }
        });
        assert_eq!(s.config().unwrap().profiles.len(), 60);
        let refused = s.change(|c| {
            c.profiles.clear();
            Err::<(), _>("no".into())
        });
        assert!(refused.is_err() && s.config().unwrap().profiles.len() == 60);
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
        let config = |n: usize| Config {
            profiles: (0..n).map(|i| Profile::new(&format!("N{i}"), "https://fw", "u")).collect(),
            ..Config::default()
        };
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
        for (seconds, text) in [
            (0, "0 min"),
            (59, "0 min"),
            (60, "1 min"),
            (3599, "59 min"),
            (3600, "1 h"),
            (3660, "1 h 1 min"),
            (90_000, "25 h"),
        ] {
            assert_eq!(duration(seconds), text);
        }
        let _ = duration(u64::MAX);
    }
}
