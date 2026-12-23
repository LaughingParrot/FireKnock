//! The app's log: one line for each event, written by every program of the app
//! to `app.log`. Passwords and usernames never go in; login tokens are removed.
use crate::portal::redact;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub const FILE: &str = "app.log";
const OLDER: [&str; 3] = ["app.1.log", "app.2.log", "app.3.log"];

/// Whether a file with this name is the log, or an older part of it.
pub fn is_log(name: &str) -> bool {
    name == FILE || OLDER.contains(&name)
}

const LARGEST: u64 = 256 * 1024;
const LONGEST: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Written only when the user turned the detailed log on.
    Debug,
    Info,
    Warn,
    Error,
}

/// The parts of the app. Each has its own health; see [`crate::health`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    App,
    Settings,
    Storage,
    Adapter,
    Internet,
    Portal,
    Login,
    Passwords,
    Vpn,
    Notifications,
    Window,
}

const LEVELS: [(Level, &str); 4] =
    [(Level::Debug, "DEBUG"), (Level::Info, "INFO"), (Level::Warn, "WARN"), (Level::Error, "ERROR")];
const PARTS: [(Part, &str); 11] = [
    (Part::App, "app"),
    (Part::Settings, "settings"),
    (Part::Storage, "storage"),
    (Part::Adapter, "adapter"),
    (Part::Internet, "internet"),
    (Part::Portal, "portal"),
    (Part::Login, "login"),
    (Part::Passwords, "passwords"),
    (Part::Vpn, "vpn"),
    (Part::Notifications, "notifications"),
    (Part::Window, "window"),
];

fn name<T: PartialEq + Copy>(list: &[(T, &'static str)], value: T) -> &'static str {
    list.iter().find(|(v, _)| *v == value).map_or("", |(_, n)| n)
}

fn value<T: Copy>(list: &[(T, &'static str)], name: &str) -> Option<T> {
    list.iter().find(|(_, n)| *n == name).map(|(v, _)| *v)
}

impl Level {
    pub fn name(self) -> &'static str {
        name(&LEVELS, self)
    }
}

impl Part {
    pub fn name(self) -> &'static str {
        name(&PARTS, self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub time: u64,
    pub level: Level,
    /// `watcher`, `window` or `command`.
    pub program: String,
    pub part: Part,
    pub text: String,
}

/// This process's folder and program name.
static PROCESS: OnceLock<(PathBuf, &'static str)> = OnceLock::new();
static DETAILED: AtomicBool = AtomicBool::new(false);

/// Names this program in the log and lets [`debug`] write to it.
pub fn begin(folder: &Path, program: &'static str) {
    let _ = PROCESS.set((folder.to_path_buf(), program));
}

pub fn set_detailed(on: bool) {
    DETAILED.store(on, Ordering::Relaxed);
}

/// For code that has no [`crate::store::Store`], such as each web request.
pub fn debug(part: Part, text: impl FnOnce() -> String) {
    if DETAILED.load(Ordering::Relaxed) {
        note(Level::Debug, part, &text());
    }
}

/// Writes to this process's own log. Does nothing before [`begin`].
pub fn note(level: Level, part: Part, text: &str) {
    if let Some((folder, _)) = PROCESS.get() {
        write(folder, level, part, text);
    }
}

/// Adds a line. Three older files are kept, so the log can't grow forever.
pub fn write(folder: &Path, level: Level, part: Part, text: &str) {
    if level == Level::Debug && !DETAILED.load(Ordering::Relaxed) {
        return;
    }
    let path = folder.join(FILE);
    if fs::metadata(&path).is_ok_and(|m| m.len() > LARGEST) {
        for (from, to) in [(OLDER[1], OLDER[2]), (OLDER[0], OLDER[1]), (FILE, OLDER[0])] {
            let _ = fs::rename(folder.join(from), folder.join(to));
        }
    }
    let program = PROCESS.get().map_or("command", |(_, p)| p);
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST).collect();
    let line =
        format!("{} {} {program}/{} {}\n", stamp(crate::store::now()), level.name(), part.name(), redact(&text, &[]));
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        // One write for one line, because several programs can write at once.
        let _ = f.write_all(line.as_bytes());
    }
}

/// The last entries, newest first.
pub fn recent(folder: &Path, count: usize) -> Vec<Entry> {
    let mut found = Vec::new();
    for file in [FILE].iter().chain(&OLDER) {
        let bytes = fs::read(folder.join(file)).unwrap_or_default();
        found.extend(String::from_utf8_lossy(&bytes).lines().rev().filter_map(parse).take(count - found.len()));
        if found.len() >= count {
            break;
        }
    }
    found
}

pub fn parse(line: &str) -> Option<Entry> {
    let mut words = line.splitn(4, ' ');
    let (time, level, from, text) = (words.next()?, words.next()?, words.next()?, words.next()?);
    let (program, part) = from.split_once('/')?;
    Some(Entry {
        time: read_stamp(time)?,
        level: value(&LEVELS, level)?,
        program: program.into(),
        part: value(&PARTS, part)?,
        text: text.into(),
    })
}

/// Unix seconds as `2026-12-23T10:57:03Z`.
pub fn stamp(time: u64) -> String {
    let (days, s) = ((time / 86_400).min(100_000_000) as i64, time % 86_400);
    // Counts in 400-year steps that start on 1 March, so leap days come last.
    let z = days + 719_468;
    let (era, day) = (z / 146_097, z % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let (d, month) = (of_year - (153 * m + 2) / 5 + 1, if m < 10 { m + 3 } else { m - 9 });
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

pub fn read_stamp(text: &str) -> Option<u64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let numbers = |t: &str, by: char| {
        t.split(by).map(|n| n.parse::<i64>().ok().filter(|n| (0..=9999).contains(n))).collect::<Option<Vec<_>>>()
    };
    let (d, t) = (numbers(date, '-')?, numbers(time, ':')?);
    let ([y, m, d], [h, min, s]) = (<[i64; 3]>::try_from(d).ok()?, <[i64; 3]>::try_from(t).ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let (era, of_era) = (y / 400, y % 400);
    let of_year = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + s).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_times() {
        for (time, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_798_023_423, "2026-12-23T10:57:03Z"),
            (4_107_542_399, "2100-02-28T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(stamp(time), text);
            assert_eq!(read_stamp(text), Some(time));
        }
        for t in (0..200_000).map(|d| d * 86_399) {
            assert_eq!(read_stamp(&stamp(t)), Some(t));
        }
        for bad in [
            "",
            "Z",
            "TZ",
            "2026-13-01T00:00:00Z",
            "2026-1T1Z",
            "1969-12-31T23:59:59Z",
            "99999999999999-1-1T0:0:0Z",
            "é-é-éTé:é:éZ",
        ] {
            assert_eq!(read_stamp(bad), None, "{bad}");
        }
        let _ = stamp(u64::MAX);
    }

    #[test]
    fn one_line_for_each_event_without_tokens() {
        let folder = tempfile::tempdir().unwrap();
        let f = folder.path();
        write(f, Level::Info, Part::App, "started");
        write(f, Level::Error, Part::Portal, "no form at\n  https://fw/fgtauth?0e05ab\n 5 lines");
        write(f, Level::Debug, Part::Internet, "not asked for");
        let log = recent(f, 10);
        assert_eq!(log.len(), 2, "{log:?}");
        assert_eq!(
            (log[0].level, log[0].part, log[0].text.as_str()),
            (Level::Error, Part::Portal, "no form at https://fw/fgtauth?[removed] 5 lines")
        );
        assert_eq!((log[1].text.as_str(), log[1].program.as_str()), ("started", "command"));
        assert_eq!(recent(f, 1).len(), 1);
    }

    #[test]
    fn a_damaged_log_is_survived() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(FILE), b"\xff broken\n5 old format\n\n2026-12-23T10:57:03Z INFO watcher/nothing x\n2026-12-23T10:57:03Z INFO watcher/login \xff fine\nhalf a li").unwrap();
        let log = recent(folder.path(), 10);
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].text.contains("fine"));
    }

    #[test]
    fn the_log_cannot_grow_forever() {
        let folder = tempfile::tempdir().unwrap();
        let long = "x".repeat(10_000);
        for i in 0..1500 {
            write(folder.path(), Level::Info, Part::App, &format!("{i} {long}"));
        }
        let size: u64 = fs::read_dir(folder.path()).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
        assert!(size < 1_200_000, "{size}");
        // Reading continues in the older files, in order.
        let log = recent(folder.path(), 400);
        let numbers: Vec<u32> = log.iter().map(|e| e.text.split(' ').next().unwrap().parse().unwrap()).collect();
        assert_eq!(numbers, (1100..1500).rev().collect::<Vec<_>>());
    }
}
