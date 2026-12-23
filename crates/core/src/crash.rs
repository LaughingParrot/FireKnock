//! Crash files. When a program of the app crashes, freezes or meets a problem it
//! can't explain, it writes what happened to the `crashes` folder. Nothing is
//! sent; see [`crate::report`] for how the user can.
use crate::log::{self, Part};
use crate::store::now;
use std::backtrace::Backtrace;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const FOLDER: &str = "crashes";
const MOST: usize = 20;
const TITLE: &str = "FireKnock crash file";

/// What the program was doing, for the crash file.
static DOING: Mutex<String> = Mutex::new(String::new());
static BEATS: AtomicU64 = AtomicU64::new(0);
static RESTING: AtomicBool = AtomicBool::new(false);
/// Rust reports its own crash, and then ends the program with a signal.
static REPORTED: AtomicBool = AtomicBool::new(false);
static FOLDER_PATH: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Crash {
    pub path: PathBuf,
    /// `panic` for a mistake Rust caught, `fault` for one the system caught,
    /// `freeze`, or `problem` when the app still runs.
    pub kind: String,
    pub time: u64,
    pub version: String,
    pub system: String,
    pub program: String,
    pub thread: String,
    pub doing: String,
    pub message: String,
    pub place: String,
    pub trace: String,
    pub log: String,
}

impl Crash {
    /// The same for two crashes with the same cause.
    pub fn signature(&self) -> String {
        // Numbers in a message, such as an index, differ each time. Problems name
        // no place, so there the message is all there is.
        let steady = |t: &str| t.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
        let message = if self.place.is_empty() { steady(&self.message) } else { String::new() };
        format!("{} {} {} {message}", self.kind, self.program, self.place)
    }

    fn to_text(&self) -> String {
        let line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut out = header(&self.program, &self.version, &self.system);
        for (name, value) in [
            ("Kind", &self.kind),
            ("Time", &log::stamp(self.time)),
            ("Thread", &self.thread),
            ("Doing", &self.doing),
            ("Message", &self.message),
            ("Place", &self.place),
        ] {
            if !value.is_empty() {
                out += &format!("{name}: {}\n", line(value));
            }
        }
        for (name, text) in [("Trace", &self.trace), ("Log", &self.log)] {
            if !text.is_empty() {
                out += &format!("\n== {name}\n{}\n", text.trim_end());
            }
        }
        out
    }

    /// Files can end early, because a crashing program wrote them.
    fn read(path: &Path) -> Option<Self> {
        let bytes = fs::read(path).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix(TITLE)?;
        let mut c = Self { path: path.to_path_buf(), ..Self::default() };
        let mut sections = text.split("\n== ");
        for (name, value) in sections.next()?.lines().filter_map(|l| l.split_once(": ")) {
            let value = value.trim();
            match name {
                // A program caught in a fault can't work out the date.
                "Time" => c.time = log::read_stamp(value).or_else(|| value.parse().ok()).unwrap_or_default(),
                "Kind" => c.kind = value.into(),
                "Version" => c.version = value.into(),
                "System" => c.system = value.into(),
                "Program" => c.program = value.into(),
                "Thread" => c.thread = value.into(),
                "Doing" => c.doing = value.into(),
                "Message" => c.message = value.into(),
                "Place" => c.place = value.into(),
                _ => {}
            }
        }
        for (name, body) in sections.filter_map(|s| s.split_once('\n')) {
            match name.trim() {
                "Trace" => c.trace = body.trim_end().into(),
                "Log" => c.log = body.trim_end().into(),
                _ => {}
            }
        }
        Some(c).filter(|c| !c.kind.is_empty())
    }
}

fn header(program: &str, version: &str, system: &str) -> String {
    format!("{TITLE}\nVersion: {version}\nSystem: {system}\nProgram: {program}\n")
}

/// Every crash file, newest first.
pub fn all(folder: &Path) -> Vec<Crash> {
    let files = fs::read_dir(folder.join(FOLDER)).into_iter().flatten().flatten();
    let mut found: Vec<_> = files.filter_map(|f| Crash::read(&f.path())).collect();
    found.sort_by(|a, b| (b.time, &b.path).cmp(&(a.time, &a.path)));
    found
}

/// Writes a crash file, adding the version, system and last log lines.
pub fn save(folder: &Path, crash: Crash) {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let files = folder.join(FOLDER);
    let _ = fs::create_dir_all(&files);
    let lines: Vec<_> = log::recent(folder, 40)
        .into_iter()
        .rev()
        .map(|e| format!("{} {} {}/{} {}", log::stamp(e.time), e.level.name(), e.program, e.part.name(), e.text))
        .collect();
    let clean = |t: &str| crate::portal::redact(t, &[]);
    let crash = Crash {
        version: env!("CARGO_PKG_VERSION").into(),
        system: system(),
        log: lines.join("\n"),
        message: clean(&crash.message),
        doing: clean(&crash.doing),
        ..crash
    };
    let name = format!(
        "{}-{}-{}-{}.txt",
        crash.kind,
        log::stamp(crash.time).replace(':', ""),
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    );
    let _ = fs::write(files.join(name), crash.to_text());
    let part = if crash.program == "window" { Part::Window } else { Part::App };
    log::write(folder, log::Level::Error, part, &format!("{} in the {}: {}", crash.kind, crash.program, crash.message));
    tidy(folder);
}

fn tidy(folder: &Path) {
    for old in all(folder).into_iter().skip(MOST) {
        let _ = fs::remove_file(old.path);
    }
}

/// Notes something that went wrong and that the user can't fix, once for each
/// cause, so it can be reported like a crash.
pub fn problem(folder: &Path, program: &str, part: Part, message: &str) {
    let c = Crash {
        kind: "problem".into(),
        time: now(),
        program: program.into(),
        doing: part.name().into(),
        message: message.into(),
        ..Crash::default()
    };
    let same = |o: &Crash| o.signature() == c.signature() && o.version == env!("CARGO_PKG_VERSION");
    if !all(folder).iter().any(same) {
        save(folder, c);
    }
}

/// Marks a program as running, to notice when it ends without a word.
pub struct Session(PathBuf);

impl Session {
    pub fn start(folder: &Path, program: &str) -> Self {
        let marker = folder.join(format!("running-{program}"));
        if let Ok(started) = fs::read_to_string(&marker)
            && let Some(started) = log::read_stamp(started.trim())
            && !all(folder).iter().any(|c| c.program == program && c.time >= started)
        {
            log::write(
                folder,
                log::Level::Info,
                Part::App,
                "the last run ended without finishing, as after a restart, a sign-out or being closed by the system",
            );
        }
        let _ = fs::write(&marker, log::stamp(now()));
        log::write(
            folder,
            log::Level::Info,
            Part::App,
            &format!("started version {} on {}", env!("CARGO_PKG_VERSION"), system()),
        );
        Self(marker)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Call first in each program. From then on, a crash leaves a file behind.
pub fn catch(folder: &Path, program: &'static str) {
    if FOLDER_PATH.set(folder.to_path_buf()).is_err() {
        return; // already done
    }
    log::begin(folder, program);
    let _ = fs::create_dir_all(folder.join(FOLDER));
    let usual = std::panic::take_hook();
    let place = folder.to_path_buf();
    std::panic::set_hook(Box::new(move |info| {
        REPORTED.store(true, Ordering::SeqCst);
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".into());
        let at = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file().replace('\\', "/"), l.line(), l.column()))
            .unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        // `#` adds the addresses, which matter where the names are left out.
        let trace = format!("Program loaded at {:#x}\n{:#}", native::base(), Backtrace::force_capture());
        save(
            &place,
            Crash {
                kind: "panic".into(),
                time: now(),
                program: program.into(),
                thread,
                doing: doing(),
                message,
                place: at,
                trace,
                ..Crash::default()
            },
        );
        usual(info);
    }));
    native::watch(folder, program);
    tidy(folder);
}

fn doing() -> String {
    DOING.try_lock().map(|d| d.clone()).unwrap_or_default()
}

/// Says that the program is alive, and what it's about to do.
pub fn beat(doing: &str) {
    BEATS.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut d) = DOING.try_lock()
        && *d != doing
    {
        doing.clone_into(&mut d);
    }
}

/// While resting, no beats are expected: there is no window to freeze.
pub fn rest(on: bool) {
    RESTING.store(on, Ordering::Relaxed);
}

/// Writes a crash file if nothing calls [`beat`] for `longest`.
pub fn watch_for_freezes(program: &'static str, longest: Duration) {
    #[cfg(debug_assertions)]
    let longest = if std::env::var_os("FIREKNOCK_TEST_CRASH").is_some() { Duration::from_secs(5) } else { longest };
    const STEP: Duration = Duration::from_secs(5);
    let limit = longest.as_secs() / STEP.as_secs();
    let _ = std::thread::Builder::new().name("freeze watch".into()).spawn(move || {
        // Counts its own steps instead of reading a clock, because a clock can go
        // on while the computer sleeps.
        let (mut last, mut quiet) = (0, 0);
        loop {
            std::thread::sleep(STEP);
            let beats = BEATS.load(Ordering::Relaxed);
            // An open menu stops the window's timers, but that isn't a freeze.
            let fine = beats != last || RESTING.load(Ordering::Relaxed) || native::menu_open();
            (last, quiet) = if !fine { (last, quiet + 1) } else { (beats, 0) };
            if quiet == limit.max(1)
                && let Some(folder) = FOLDER_PATH.get()
            {
                let doing = doing();
                save(
                    folder,
                    Crash {
                        kind: "freeze".into(),
                        time: now(),
                        program: program.into(),
                        message: format!("no sign of life for {} seconds", longest.as_secs()),
                        place: doing.clone(),
                        doing,
                        ..Crash::default()
                    },
                );
            }
        }
    });
}

/// Such as `Windows 10.0.26300, x86_64`.
pub fn system() -> String {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| format!("{}, {}", native::system(), std::env::consts::ARCH)).clone()
}

/// Ends the program in different ways, to test this file.
#[cfg(debug_assertions)]
pub fn test_crash() {
    #[allow(unconditional_recursion)]
    fn endless(n: u64) -> u64 {
        std::hint::black_box([n; 64])[3] + endless(n + 1)
    }
    match std::env::var("FIREKNOCK_TEST_CRASH").as_deref() {
        Ok("panic") => {
            let list: Vec<u8> = vec![];
            let _ = std::hint::black_box(&list)[std::hint::black_box(7)];
        }
        // SAFETY: not safe, which is the point.
        Ok("fault") => unsafe { std::ptr::write_volatile(std::hint::black_box(16) as *mut u8, 1) },
        Ok("overflow") => {
            std::hint::black_box(endless(0));
        }
        Ok("freeze") => std::thread::sleep(Duration::from_secs(3600)),
        _ => {}
    }
}

/// Text built without asking for memory, which a crashed program may not be
/// able to give.
#[cfg_attr(target_os = "android", allow(dead_code))]
struct Fixed {
    bytes: [u8; 3000],
    len: usize,
}

impl std::fmt::Write for Fixed {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let n = s.len().min(self.bytes.len() - self.len);
        self.bytes[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

#[cfg_attr(target_os = "android", allow(dead_code))]
impl Fixed {
    const fn new() -> Self {
        Self { bytes: [0; 3000], len: 0 }
    }
    fn text(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::fmt::Write;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, WriteFile,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

    /// The file's path and first lines, ready before anything goes wrong.
    static READY: OnceLock<(Vec<u16>, String)> = OnceLock::new();

    pub fn base() -> usize {
        // SAFETY: null asks for this program itself.
        unsafe { GetModuleHandleW(std::ptr::null()) as usize }
    }

    /// Whether the program in front has a menu open.
    pub fn menu_open() -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GUI_POPUPMENUMODE, GUITHREADINFO, GetGUIThreadInfo};
        // SAFETY: a zeroed struct with its size set is what the call wants, and 0
        // means the thread in front.
        unsafe {
            let mut i: GUITHREADINFO = std::mem::zeroed();
            i.cbSize = size_of_val(&i) as u32;
            GetGUIThreadInfo(0, &mut i) != 0 && i.flags & GUI_POPUPMENUMODE != 0
        }
    }

    pub fn system() -> String {
        // SAFETY: a zeroed struct with its size set is what the call wants.
        let v = unsafe {
            let mut v: windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW = std::mem::zeroed();
            v.dwOSVersionInfoSize = size_of_val(&v) as u32;
            RtlGetVersion(&mut v);
            v
        };
        let name = if v.dwBuildNumber >= 22_000 { "11".into() } else { v.dwMajorVersion.to_string() };
        format!("Windows {name} (build {})", v.dwBuildNumber)
    }

    pub fn watch(folder: &Path, program: &str) {
        let name = format!("fault-{}-{}.txt", log::stamp(now()).replace(':', ""), std::process::id());
        let path = folder.join(FOLDER).join(name).as_os_str().encode_wide().chain([0]).collect();
        let _ = READY.set((path, header(program, env!("CARGO_PKG_VERSION"), &super::system()) + "Kind: fault\n"));
        // SAFETY: the function stays valid for as long as the program runs.
        unsafe { SetUnhandledExceptionFilter(Some(fault)) };
    }

    unsafe extern "system" fn fault(info: *const EXCEPTION_POINTERS) -> i32 {
        if REPORTED.swap(true, Ordering::SeqCst) {
            return 0;
        }
        let Some((path, head)) = READY.get() else { return 0 };
        let mut out = Fixed::new();
        // SAFETY: Windows passes valid details, and every buffer has its length given.
        unsafe {
            let record = &*(*info).ExceptionRecord;
            let base = base();
            let at = record.ExceptionAddress as usize;
            let _ = write!(
                out,
                "{head}Time: {}\nMessage: {} (code {:#x})\nPlace: program+{:#x}\n\n== Trace\n",
                now(),
                meaning(record.ExceptionCode as u32),
                record.ExceptionCode as u32,
                at.wrapping_sub(base)
            );
            let mut frames = [std::ptr::null_mut(); 40];
            let count = RtlCaptureStackBackTrace(0, 40, frames.as_mut_ptr(), std::ptr::null_mut());
            for f in &frames[..count as usize] {
                let _ = writeln!(out, "program+{:#x}", (*f as usize).wrapping_sub(base));
            }
            let file = CreateFileW(
                path.as_ptr(),
                FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            );
            if file != INVALID_HANDLE_VALUE {
                WriteFile(file, out.text().as_ptr(), out.text().len() as u32, &mut 0, std::ptr::null_mut());
                CloseHandle(file);
            }
        }
        0 // let Windows do what it always does
    }

    fn meaning(code: u32) -> &'static str {
        match code {
            0xC000_0005 => "used memory it doesn't own",
            0xC000_00FD => "ran out of stack",
            0xC000_001D => "ran an instruction this processor doesn't have",
            0xC000_0094 => "divided by zero",
            0xC000_0374 => "damaged its memory",
            _ => "stopped by Windows",
        }
    }
}

#[cfg(all(unix, not(target_os = "android")))]
mod native {
    use super::*;
    use std::ffi::{CString, c_int, c_void};
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;

    static READY: OnceLock<(CString, String)> = OnceLock::new();
    /// Not on the stack, because the spare one a crash runs on is small.
    struct Text(std::cell::UnsafeCell<Fixed>);
    // SAFETY: only the first crash uses it, and `REPORTED` lets only one through.
    unsafe impl Sync for Text {}
    static TEXT: Text = Text(std::cell::UnsafeCell::new(Fixed::new()));
    /// Room for finding the trace. Rust's own spare stack has about 8 KB.
    const SPARE: usize = 128 * 1024;
    const SIGNALS: [(c_int, &str); 6] = [
        (libc::SIGSEGV, "used memory it doesn't own"),
        (libc::SIGBUS, "used memory it can't reach"),
        (libc::SIGILL, "ran an instruction this processor doesn't have"),
        (libc::SIGFPE, "did impossible arithmetic"),
        (libc::SIGTRAP, "stopped itself"),
        (libc::SIGABRT, "stopped itself"),
    ];

    #[cfg(any(target_env = "gnu", target_vendor = "apple"))]
    unsafe extern "C" {
        fn backtrace(buffer: *mut *mut c_void, size: c_int) -> c_int;
        fn backtrace_symbols_fd(buffer: *const *mut c_void, size: c_int, fd: c_int);
    }

    pub fn base() -> usize {
        // SAFETY: only asks which file holds this function.
        unsafe {
            let mut info: libc::Dl_info = std::mem::zeroed();
            libc::dladdr(base as fn() -> usize as *const c_void, &mut info);
            info.dli_fbase as usize
        }
    }

    pub fn menu_open() -> bool {
        false
    }

    pub fn system() -> String {
        if cfg!(target_os = "macos") {
            let text = fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").unwrap_or_default();
            let version = text
                .split("<key>ProductVersion</key>")
                .nth(1)
                .and_then(|t| t.split("<string>").nth(1)?.split('<').next())
                .unwrap_or("?");
            return format!("macOS {version}");
        }
        let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
        text.lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map_or("Linux".into(), |n| n.trim_matches('"').to_string())
    }

    pub fn watch(folder: &Path, program: &str) {
        let name = format!("fault-{}-{}.txt", log::stamp(now()).replace(':', ""), std::process::id());
        let Ok(path) = CString::new(folder.join(FOLDER).join(name).as_os_str().as_bytes()) else { return };
        let _ = READY.set((path, header(program, env!("CARGO_PKG_VERSION"), &super::system()) + "Kind: fault\n"));
        // SAFETY: the handler only uses calls that are allowed in one.
        unsafe {
            // The first call loads a library, which mustn't happen in the handler.
            #[cfg(any(target_env = "gnu", target_vendor = "apple"))]
            backtrace([std::ptr::null_mut(); 1].as_mut_ptr(), 1);
            let spare = libc::mmap(
                std::ptr::null_mut(),
                SPARE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if spare != libc::MAP_FAILED {
                // Never freed, since this thread, the main one, needs it to the end.
                libc::sigaltstack(&libc::stack_t { ss_sp: spare, ss_flags: 0, ss_size: SPARE }, std::ptr::null_mut());
            }
            for (signal, _) in SIGNALS {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = fault as extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) as usize;
                // Rust gives each thread a spare stack, for when the normal one ran out.
                action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_RESETHAND;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }

    extern "C" fn fault(signal: c_int, info: *mut libc::siginfo_t, _: *mut c_void) {
        if !REPORTED.swap(true, Ordering::SeqCst)
            && let Some((path, head)) = READY.get()
        {
            // SAFETY: only the first crash gets here, so nothing else uses it.
            let out = unsafe { &mut *TEXT.0.get() };
            let meaning = SIGNALS.iter().find(|(s, _)| *s == signal).map_or("", |(_, m)| m);
            // SAFETY: the system passes valid details, and every buffer has its length given.
            unsafe {
                let address =
                    if matches!(signal, libc::SIGSEGV | libc::SIGBUS) { (*info).si_addr() as usize } else { 0 };
                let _ = write!(
                    out,
                    "{head}Time: {}\nMessage: {meaning} (signal {signal}, address {address:#x})\nPlace: signal {signal}\n\n== Trace\n",
                    libc::time(std::ptr::null_mut())
                );
                let file =
                    libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC, 0o600 as libc::c_uint);
                if file >= 0 {
                    libc::write(file, out.text().as_ptr().cast(), out.text().len());
                    #[cfg(any(target_env = "gnu", target_vendor = "apple"))]
                    {
                        // Should this hang, the alarm ends the program.
                        libc::alarm(5);
                        let mut frames = [std::ptr::null_mut(); 40];
                        let count = backtrace(frames.as_mut_ptr(), 40);
                        backtrace_symbols_fd(frames.as_ptr(), count, file);
                    }
                    libc::close(file);
                }
            }
        }
        // SA_RESETHAND put the system's own handling back, which ends the program.
        // SAFETY: raising a signal is always allowed.
        unsafe { libc::raise(signal) };
    }
}

/// Android records native crashes itself. The app picks them up at its next start.
#[cfg(target_os = "android")]
mod native {
    use super::*;
    use std::ffi::{CStr, c_char};

    fn property(name: &CStr) -> String {
        let mut value = [0 as c_char; libc::PROP_VALUE_MAX as usize];
        // SAFETY: the buffer has the size this call promises never to pass.
        unsafe {
            libc::__system_property_get(name.as_ptr(), value.as_mut_ptr());
            CStr::from_ptr(value.as_ptr()).to_string_lossy().into_owned()
        }
    }

    pub fn base() -> usize {
        0
    }
    pub fn menu_open() -> bool {
        false
    }

    pub fn system() -> String {
        format!(
            "Android {} on {} {}",
            property(c"ro.build.version.release"),
            property(c"ro.product.manufacturer"),
            property(c"ro.product.model")
        )
    }
    pub fn watch(_: &Path, _: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash(kind: &str, message: &str, place: &str, time: u64) -> Crash {
        Crash {
            kind: kind.into(),
            time,
            program: "watcher".into(),
            message: message.into(),
            place: place.into(),
            ..Crash::default()
        }
    }

    #[test]
    fn a_crash_file_is_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let f = folder.path();
        assert!(all(f).is_empty());
        log::write(f, log::Level::Info, Part::Login, "logged in");
        save(
            f,
            Crash {
                thread: "main".into(),
                doing: "opening https://fw/x?t0ken".into(),
                trace: "0: a\n1: b".into(),
                ..crash("panic", "two\nlines: yes", "src/a.rs:1:2", 1_798_023_423)
            },
        );
        let c = &all(f)[0];
        assert_eq!(
            (c.kind.as_str(), c.time, c.message.as_str(), c.place.as_str()),
            ("panic", 1_798_023_423, "two lines: yes", "src/a.rs:1:2")
        );
        assert_eq!((c.trace.as_str(), c.thread.as_str()), ("0: a\n1: b", "main"));
        assert!(c.log.ends_with("logged in") && !c.doing.contains("t0ken"), "{c:?}");
        assert!(!c.system.is_empty() && !c.version.is_empty());
    }

    #[test]
    fn damaged_and_unfinished_files_are_survived() {
        let folder = tempfile::tempdir().unwrap();
        let files = folder.path().join(FOLDER);
        fs::create_dir_all(files.join("a folder")).unwrap();
        for (name, text) in
            [("empty", &b""[..]), ("other", b"hello"), ("bytes", b"\xff\xfe\x00"), ("only a title", TITLE.as_bytes())]
        {
            fs::write(files.join(name), text).unwrap();
        }
        fs::write(files.join("half"), format!("{TITLE}\nKind: fault\nTime: 1798023423\nMessage: used mem")).unwrap();
        let found = all(folder.path());
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].time, found[0].message.as_str()), (1_798_023_423, "used mem"));
    }

    #[test]
    fn old_files_make_room() {
        let folder = tempfile::tempdir().unwrap();
        for i in 0..30 {
            save(folder.path(), crash("panic", "x", &format!("a.rs:{i}"), 1000 + i));
        }
        let left = all(folder.path());
        assert_eq!((left.len(), left[0].time, left[MOST - 1].time), (MOST, 1029, 1010));
    }

    #[test]
    fn the_same_problem_is_noted_once() {
        let folder = tempfile::tempdir().unwrap();
        for i in 0..5 {
            problem(folder.path(), "watcher", Part::Portal, &format!("unknown answer (status {i})"));
        }
        problem(folder.path(), "watcher", Part::Storage, "disk full");
        assert_eq!(all(folder.path()).len(), 2);
    }

    #[test]
    fn causes_are_told_apart() {
        let same = |a: Crash, b: Crash| a.signature() == b.signature();
        assert!(same(crash("panic", "index 7", "a.rs:1", 1), crash("panic", "index 9 of 3", "a.rs:1", 2)));
        assert!(!same(crash("panic", "x", "a.rs:1", 1), crash("panic", "x", "a.rs:2", 1)));
        assert!(!same(crash("problem", "x", "", 1), crash("problem", "y", "", 1)));
    }
}
