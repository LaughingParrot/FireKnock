//! How each part of the app is doing. Every change is logged, so the log tells
//! what went wrong first.
use crate::log::{self, Level, Part};
use crate::store::{now, read, replace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FILE: &str = "health.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Good,
    /// Not in use right now, such as a VPN that isn't connected.
    Idle,
    /// Works in part, or waits for the user.
    Attention,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub health: Health,
    pub detail: String,
    /// When it became so.
    pub since: u64,
}

/// Written by the watcher only.
pub struct Board {
    folder: PathBuf,
    checks: BTreeMap<Part, Check>,
}

impl Board {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.to_path_buf(), checks: BTreeMap::new() }
    }

    /// Notes how a part is doing. Does nothing if that hasn't changed, so a
    /// detail shouldn't have values that always differ, such as durations.
    pub fn set(&mut self, part: Part, health: Health, detail: &str) {
        let detail = crate::portal::redact(detail, &[]);
        if self.checks.get(&part).is_some_and(|c| c.health == health && c.detail == detail) {
            return;
        }
        let level = match health {
            Health::Good | Health::Idle => Level::Info,
            Health::Attention => Level::Warn,
            Health::Failed => Level::Error,
        };
        log::write(&self.folder, level, part, &detail);
        self.checks.insert(part, Check { health, detail, since: now() });
        let saved = serde_json::to_string_pretty(&self.checks)
            .map_err(|e| e.to_string())
            .and_then(|t| replace(&self.folder.join(FILE), &t));
        if let Err(e) = saved {
            log::write(&self.folder, Level::Error, Part::Storage, &format!("couldn't save the health: {e}"));
        }
    }

    pub fn get(&self, part: Part) -> Option<Health> {
        self.checks.get(&part).map(|c| c.health)
    }
}

pub fn load(folder: &Path) -> BTreeMap<Part, Check> {
    read(&folder.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_are_saved_and_logged() {
        let folder = tempfile::tempdir().unwrap();
        let f = folder.path();
        assert!(load(f).is_empty());
        let mut board = Board::new(f);
        for _ in 0..3 {
            board.set(Part::Internet, Health::Good, "Working");
        }
        board.set(Part::Internet, Health::Failed, "No answer from https://x/?secret");
        board.set(Part::Vpn, Health::Idle, "Not connected");
        let log = log::recent(f, 10);
        assert_eq!(log.iter().rev().map(|e| e.level).collect::<Vec<_>>(), [Level::Info, Level::Error, Level::Info]);
        let saved = load(f);
        assert_eq!((saved.len(), saved[&Part::Internet].health), (2, Health::Failed));
        assert!(!saved[&Part::Internet].detail.contains("secret"));
        std::fs::write(f.join(FILE), "{\"internet\":5}").unwrap();
        assert!(load(f).is_empty());
    }
}
