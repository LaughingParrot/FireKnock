//! Files in the user's app folder. The window and the watcher talk through them.
use crate::config::Config;
use crate::vpn::Memory;
use crate::wake::wake;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
        match fs::read_to_string(self.config_path()) {
            Ok(text) => Config::parse(&text).map_err(|e| format!("{}: {e}", self.config_path().display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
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
        serde_json::from_str(&fs::read_to_string(self.dir.join("state.json")).ok()?).ok()
    }

    pub fn save_state(&self, state: &State) -> Result<(), String> {
        replace(&self.dir.join("state.json"), &serde_json::to_string_pretty(state).map_err(|e| e.to_string())?)
    }

    pub fn memory(&self) -> Memory {
        fs::read_to_string(self.dir.join("vpn.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save_memory(&self, memory: &Memory) -> Result<(), String> {
        replace(&self.dir.join("vpn.json"), &serde_json::to_string_pretty(memory).map_err(|e| e.to_string())?)
    }

    pub fn request_vpn(&self, request: &VpnRequest) -> Result<(), String> {
        self.ask("vpn-request", &serde_json::to_string(request).map_err(|e| e.to_string())?)
    }

    pub fn take_vpn_request(&self) -> Option<VpnRequest> {
        let path = self.dir.join("vpn-request");
        let text = fs::read_to_string(&path).ok()?;
        fs::remove_file(path).ok()?;
        serde_json::from_str(&text).ok()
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
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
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
        let text = fs::read_to_string(self.dir.join("watcher.log")).unwrap_or_default();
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
            let _ = writeln!(f, "{} {line}", now());
        }
    }
}

/// Swaps in a complete new file, so a reader never sees half of one.
fn replace(path: &Path, text: &str) -> Result<(), String> {
    let part = path.with_extension("part");
    fs::write(&part, text).and_then(|()| fs::rename(&part, path)).map_err(|e| format!("{}: {e}", path.display()))
}
