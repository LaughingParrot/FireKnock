//! Installs, updates and uninstalls the app on Windows, for one account and without
//! administrator rights. The downloaded file only unpacks the programs and starts
//! this, so the window looks like the rest of the app.
use crate::{InstallStep, InstallerWindow, Theme, palette, put_colors};
use slint::{ComponentHandle, Timer, TimerMode};
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    ShellLink,
};
use windows::core::{GUID, HSTRING, Interface, PWSTR};
use windows_registry::CURRENT_USER;

const WINDOW: &str = "fireknock.exe";
const WATCHER: &str = "fireknock-watcher.exe";
const LINK: &str = "FireKnock.lnk";
const NO_WINDOW: u32 = 0x0800_0000;

/// Where everything goes. Tests use other places.
#[derive(Clone)]
struct Places {
    app: PathBuf,
    menu: PathBuf,
    desktop: PathBuf,
    /// Where Windows lists installed apps, and what starts at sign-in.
    list: String,
    starts: [String; 2],
}

fn known(id: &GUID) -> Result<PathBuf, String> {
    // SAFETY: Windows returns a text that ends with a zero, which is freed once.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.to_string())?;
        let path = text.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(text.0.cast()));
        path.map(PathBuf::from)
    }
}

impl Places {
    fn real() -> Result<Self, String> {
        let windows = r"Software\Microsoft\Windows\CurrentVersion";
        Ok(Self {
            app: known(&FOLDERID_LocalAppData)?.join("FireKnock"),
            menu: known(&FOLDERID_Programs)?,
            desktop: known(&FOLDERID_Desktop)?,
            list: format!(r"{windows}\Uninstall\FireKnock"),
            starts: [format!(r"{windows}\Run"), format!(r"{windows}\Explorer\StartupApproved\Run")],
        })
    }

    fn installed(&self) -> bool {
        self.app.join(WINDOW).exists()
    }

    /// Installs the programs from `source`, or replaces an earlier version. It either
    /// finishes, or leaves everything as it was.
    fn install(&self, source: &Path, desktop: bool) -> Result<(), String> {
        let _only = self.lock()?;
        self.stop();
        self.recover()?;
        let update = self.installed();
        fs::create_dir_all(&self.app).map_err(|e| format!("{}: {e}", self.app.display()))?;
        let result = self.replace_programs(source).and_then(|()| self.announce(desktop));
        if result.is_err() {
            self.undo(update);
        } else {
            // The new version works, even if an old file is still held by something.
            let _ = self.each(|_, _, old| remove(old));
        }
        result
    }

    /// Two setups at once would mix their files. Windows frees the lock even if this
    /// program is killed.
    fn lock(&self) -> Result<fs::File, String> {
        const DELETE: u32 = 0x0001_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        const BUSY: i32 = 32; // another program has the file open
        let path = self.app.with_extension("setup");
        fs::File::options()
            .create(true)
            .access_mode(GENERIC_WRITE | DELETE)
            .write(true)
            .share_mode(0)
            .custom_flags(DELETE_ON_CLOSE)
            .open(&path)
            .map_err(|e| match e.raw_os_error() {
                Some(BUSY) => "FireKnock is already being installed or uninstalled in another window.".into(),
                _ => format!("{}: {e}", path.display()),
            })
    }

    /// Runs `act` for both programs, with the names of the file, the new version on its
    /// way in, and the old one that is kept until the end.
    fn each(&self, act: impl Fn(&Path, &Path, &Path) -> Result<(), String>) -> Result<(), String> {
        [WINDOW, WATCHER].iter().try_for_each(|name| {
            let file = self.app.join(name);
            act(&file, &file.with_extension("new"), &file.with_extension("old"))
        })
    }

    /// Repairs what a setup left when the power went out: the old version returns.
    fn recover(&self) -> Result<(), String> {
        self.each(|file, new, old| {
            if old.exists() {
                patiently(file, || fs::rename(old, file))?;
            }
            remove(new)
        })
    }

    fn replace_programs(&self, source: &Path) -> Result<(), String> {
        // Both must be safely on the disk before either is replaced.
        self.each(|file, new, _| {
            let from = source.join(file.file_name().unwrap_or_default());
            fs::copy(&from, new)
                .and_then(|_| fs::File::options().write(true).open(new)?.sync_all())
                .map_err(|e| format!("{}: {e}", new.display()))
        })?;
        self.each(|file, new, old| {
            if file.exists() {
                patiently(file, || fs::rename(file, old))?;
            }
            patiently(file, || fs::rename(new, file))
        })
    }

    /// Tells Windows about the app and makes the shortcuts.
    fn announce(&self, desktop: bool) -> Result<(), String> {
        shortcut(&self.menu.join(LINK), &self.app.join(WINDOW))?;
        if desktop {
            shortcut(&self.desktop.join(LINK), &self.app.join(WINDOW))?;
        } else {
            remove(&self.desktop.join(LINK))?;
        }
        // Last, because it says which version is installed.
        self.register().map_err(|e| format!("the list of installed apps: {e}"))
    }

    fn undo(&self, update: bool) {
        let _ = self.recover();
        if !update {
            let _ = self.clear();
        }
    }

    /// Removes the shortcuts, the programs and the entry in Windows' list.
    fn clear(&self) -> Result<(), String> {
        remove(&self.menu.join(LINK))?;
        remove(&self.desktop.join(LINK))?;
        self.each(|file, new, old| [file, new, old].into_iter().try_for_each(remove))?;
        // Stays if the user put something else in it.
        let _ = fs::remove_dir(&self.app);
        // Last, so that Windows still offers to uninstall if something failed.
        let _ = CURRENT_USER.remove_tree(&self.list);
        Ok(())
    }

    /// Lets Windows show the app in its settings, and uninstall it.
    fn register(&self) -> windows_registry::Result<()> {
        let exe = self.app.join(WINDOW).display().to_string();
        let size: u64 =
            [WINDOW, WATCHER].iter().filter_map(|n| fs::metadata(self.app.join(n)).ok()).map(|m| m.len()).sum();
        let key = CURRENT_USER.create(&self.list)?;
        for (name, value) in [
            ("DisplayName", "FireKnock"),
            ("DisplayVersion", env!("CARGO_PKG_VERSION")),
            ("DisplayIcon", &exe),
            ("Publisher", "LaughingParrot"),
            ("URLInfoAbout", env!("CARGO_PKG_REPOSITORY")),
            ("InstallLocation", &self.app.display().to_string()),
            ("UninstallString", &format!("\"{exe}\" --uninstall")),
            ("QuietUninstallString", &format!("\"{exe}\" --uninstall /S")),
        ] {
            key.set_string(name, value)?;
        }
        key.set_u32("NoModify", 1)?;
        key.set_u32("NoRepair", 1)?;
        key.set_u32("EstimatedSize", u32::try_from(size / 1024).unwrap_or(0))
    }

    /// Removes the app. The answer is a problem to tell the user about, if the app
    /// is gone but some of its data isn't.
    fn uninstall(&self, erase: bool) -> Result<Option<String>, String> {
        let _only = self.lock()?;
        self.stop();
        let mut problem = None;
        // Only the watcher can find the passwords.
        if erase {
            let done = self.watcher(&["erase", "--yes"]);
            if !done.as_ref().is_ok_and(|o| o.status.success()) {
                let why = done.map_or_else(|e| e.to_string(), |o| String::from_utf8_lossy(&o.stderr).trim().into());
                problem = Some(format!(
                    "Some of your data may be left. To check for passwords, open Credential Manager in Windows and look for names that end in fireknock. ({why})"
                ));
            }
        }
        for key in &self.starts {
            if let Ok(key) = CURRENT_USER.options().read().write().open(key) {
                let _ = key.remove_value("FireKnock");
            }
        }
        self.clear()?;
        Ok(problem)
    }

    fn watcher(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        Command::new(self.app.join(WATCHER)).args(args).stdin(Stdio::null()).creation_flags(NO_WINDOW).output()
    }

    /// Ends the installed programs, since Windows can't replace files in use. The
    /// window goes first, so it can't start the watcher again.
    fn stop(&self) {
        end(&self.app.join(WINDOW), Duration::ZERO);
        let watcher = self.app.join(WATCHER);
        if !running(&watcher).is_empty() {
            let _ = self.watcher(&["stop"]);
            end(&watcher, Duration::from_secs(4));
        }
    }
}

/// Windows and virus scanners can hold a file for a moment after its program ended.
fn patiently(path: &Path, act: impl Fn() -> std::io::Result<()>) -> Result<(), String> {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        match act() {
            Err(e) if Instant::now() > end => return Err(format!("{}: {e}", path.display())),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
            Ok(()) => return Ok(()),
        }
    }
}

fn remove(file: &Path) -> Result<(), String> {
    patiently(file, || match fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    })
}

/// The ids of the programs started from this exact file.
fn running(file: &Path) -> Vec<u32> {
    let (name, path) = (file.file_name().unwrap_or_default().to_string_lossy(), file.to_string_lossy());
    let mut found = vec![];
    // SAFETY: every structure has the size it says, and each handle is closed once.
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut p).is_ok();
        while more {
            let len = p.szExeFile.iter().position(|c| *c == 0).unwrap_or(p.szExeFile.len());
            if String::from_utf16_lossy(&p.szExeFile[..len]).eq_ignore_ascii_case(&name)
                && let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.th32ProcessID)
            {
                let mut text = [0; 1024];
                let mut len = text.len() as u32;
                if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut len).is_ok()
                    && String::from_utf16_lossy(&text[..len as usize]).to_lowercase() == path.to_lowercase()
                {
                    found.push(p.th32ProcessID);
                }
                let _ = CloseHandle(process);
            }
            more = Process32NextW(list, &mut p).is_ok();
        }
        let _ = CloseHandle(list);
    }
    found
}

/// Waits for these programs to end by themselves, then ends them.
fn end(file: &Path, patience: Duration) {
    let until = Instant::now() + patience;
    for id in running(file) {
        // SAFETY: the handle is valid until it's closed here.
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, id) else { continue };
            let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            if WaitForSingleObject(process, left) != WAIT_OBJECT_0 {
                let _ = TerminateProcess(process, 1);
                WaitForSingleObject(process, 3000);
            }
            let _ = CloseHandle(process);
        }
    }
}

fn shortcut(link: &Path, target: &Path) -> Result<(), String> {
    // SAFETY: plain calls on objects that Windows made.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let make = || -> windows::core::Result<()> {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(target))?;
            l.SetDescription(&HSTRING::from("Your Fortinet Wi-Fi login, on autopilot"))?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
        };
        make().map_err(|e| format!("{}: {e}", link.display()))
    }
}

/// A program can't delete its own file. So the uninstaller runs from a copy, and
/// that copy is deleted by Windows' command line a moment after it ends.
struct Copy(PathBuf);

impl Copy {
    fn start(from: &Path, quiet: bool) -> Result<(), String> {
        let folder = std::env::temp_dir().join(format!("fireknock-uninstall-{}", std::process::id()));
        let exe = folder.join(WINDOW);
        fs::create_dir_all(&folder)
            .and_then(|()| fs::copy(from.join(WINDOW), &exe))
            .and_then(|_| {
                let mut c = Command::new(&exe);
                c.args(["--uninstall", "--copy"]).current_dir(std::env::temp_dir());
                if quiet { c.arg("/S").spawn() } else { c.spawn() }
            })
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", folder.display()))
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let system =
            std::env::var_os("SystemRoot").map_or(PathBuf::from(r"C:\Windows"), PathBuf::from).join("System32");
        // The folder's name goes through a variable, so no character in it can matter.
        let _ = Command::new(system.join("cmd.exe"))
            .raw_arg(format!(
                r#"/d /c ping -n 3 127.0.0.1 >nul & del /q "%FIREKNOCK_COPY%\{WINDOW}" & rmdir "%FIREKNOCK_COPY%""#
            ))
            .env("FIREKNOCK_COPY", &self.0)
            .current_dir(system)
            .creation_flags(NO_WINDOW)
            .spawn();
    }
}

/// `--install` or `--uninstall`, with `/S` to do it without a window.
pub fn run(args: &[String]) -> Result<(), String> {
    let has = |a: &str| args.iter().any(|x| x.eq_ignore_ascii_case(a));
    let (removing, quiet) = (has("--uninstall"), has("/S"));
    let places = Places::real()?;
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let here = here.parent().ok_or("this program has no folder")?.to_path_buf();
    let _copy = has("--copy").then(|| Copy(here.clone()));
    if removing && !has("--copy") {
        return Copy::start(&here, quiet);
    }
    let shortcut_there = places.desktop.join(LINK).exists();
    if quiet {
        return if removing { places.uninstall(false).map(|_| ()) } else { places.install(&here, shortcut_there) };
    }
    let ui = InstallerWindow::new().map_err(|e| e.to_string())?;
    ui.set_removing(removing);
    ui.set_updating(!removing && places.installed());
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_option(!removing && shortcut_there);
    let app = places.app.clone();
    connect(
        &ui,
        move |option| {
            if removing { places.uninstall(option) } else { places.install(&here, option).map(|()| None) }
        },
    );
    ui.on_open_app(move || {
        let _ = Command::new(app.join(WINDOW)).current_dir(&app).spawn();
        let _ = slint::quit_event_loop();
    });
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        if let Some(ui) = weak.upgrade() {
            paint(&ui);
        }
    });
    paint(&ui);
    ui.run().map_err(|e| e.to_string())
}

/// Follows the system's light or dark setting.
fn paint(ui: &InstallerWindow) {
    let theme = ui.global::<Theme>();
    let c = palette::derive(palette::OWN, theme.get_dark());
    if theme.get_bg() != c.bg || theme.get_accent() != c.accent {
        put_colors(&theme, &c);
    }
}

/// Connects the buttons to `work`, which gets the switch's setting.
fn connect(ui: &InstallerWindow, work: impl Fn(bool) -> Result<Option<String>, String> + Send + Sync + 'static) {
    let (weak, work) = (ui.as_weak(), std::sync::Arc::new(work));
    ui.on_go(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_problem("".into());
        ui.set_step(InstallStep::Working);
        let (weak, work, option) = (weak.clone(), work.clone(), ui.get_option());
        std::thread::spawn(move || {
            let result = work(option);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let (step, problem) = match result {
                    Ok(problem) => (InstallStep::Done, problem.unwrap_or_default()),
                    Err(e) => (InstallStep::Failed, e),
                };
                ui.set_problem(problem.into());
                ui.set_step(step);
            });
        });
    });
    // Closing in the middle would leave half an app.
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || match weak.upgrade() {
        Some(ui) if ui.get_step() == InstallStep::Working => slint::CloseRequestResponse::KeepWindowShown,
        _ => slint::CloseRequestResponse::HideWindow,
    });
    ui.on_dismiss(|| {
        let _ = slint::quit_event_loop();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Places in a temporary folder, and registry keys of their own.
    struct Test(tempfile::TempDir, Places);
    impl Test {
        fn new(name: &str) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let at = |n: &str| folder.path().join(n);
            let key = |n: &str| format!(r"Software\FireKnock test {} {name}\{n}", std::process::id());
            let places = Places {
                app: at("app"),
                menu: at("menu"),
                desktop: at("desktop"),
                list: key("list"),
                starts: [key("run"), key("approved")],
            };
            for d in [&places.menu, &places.desktop, &at("source")] {
                fs::create_dir(d).unwrap();
            }
            for k in &places.starts {
                CURRENT_USER.create(k).unwrap().set_string("FireKnock", "x").unwrap();
                CURRENT_USER.create(k).unwrap().set_string("Another app", "x").unwrap();
            }
            Self(folder, places)
        }
        fn source(&self, window: &str) -> PathBuf {
            let source = self.0.path().join("source");
            fs::write(source.join(WINDOW), window).unwrap();
            fs::write(source.join(WATCHER), "watcher").unwrap();
            source
        }
        fn listed(&self, name: &str) -> Option<String> {
            CURRENT_USER.open(&self.1.list).ok()?.get_string(name).ok()
        }
    }
    impl Drop for Test {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(self.1.list.trim_end_matches(r"\list"));
        }
    }
    fn names(folder: &Path) -> Vec<String> {
        let mut n: Vec<_> =
            fs::read_dir(folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        n.sort();
        n
    }

    #[test]
    fn installs_updates_and_uninstalls() {
        let t = Test::new("all");
        let p = &t.1;
        p.install(&t.source("one"), true).unwrap();
        assert_eq!(names(&p.app), [WATCHER, WINDOW]);
        assert_eq!((names(&p.menu), names(&p.desktop)), (vec![LINK.to_string()], vec![LINK.to_string()]));
        assert_eq!(t.listed("DisplayVersion").as_deref(), Some(env!("CARGO_PKG_VERSION")));
        let command = format!("\"{}\" --uninstall", p.app.join(WINDOW).display());
        assert_eq!(t.listed("UninstallString"), Some(command));

        p.install(&t.source("two"), false).unwrap();
        assert_eq!(fs::read_to_string(p.app.join(WINDOW)).unwrap(), "two");
        assert!(names(&p.app).len() == 2 && names(&p.desktop).is_empty());

        fs::write(p.app.join("notes.txt"), "the user's").unwrap();
        // The watcher here isn't a program, so the data can't be deleted.
        assert!(p.uninstall(true).unwrap().unwrap().contains("Credential Manager"));
        assert_eq!(names(&p.app), ["notes.txt"]);
        assert!(names(&p.menu).is_empty() && t.listed("DisplayName").is_none());
        for k in &p.starts {
            let k = CURRENT_USER.open(k).unwrap();
            assert!(k.get_string("FireKnock").is_err() && k.get_string("Another app").is_ok());
        }
        fs::remove_file(p.app.join("notes.txt")).unwrap();
        assert_eq!(p.uninstall(false), Ok(None), "uninstalling twice is harmless");
        assert!(!p.app.exists());
    }

    #[test]
    fn a_failed_update_keeps_the_old_version() {
        let t = Test::new("failed");
        let p = &t.1;
        p.install(&t.source("one"), false).unwrap();
        let source = t.source("two");
        fs::remove_file(source.join(WATCHER)).unwrap();
        assert!(p.install(&source, false).unwrap_err().contains("fireknock-watcher"));
        assert_eq!(names(&p.app), [WATCHER, WINDOW]);
        assert_eq!(fs::read_to_string(p.app.join(WINDOW)).unwrap(), "one");
    }

    #[test]
    fn a_failed_install_leaves_nothing() {
        let t = Test::new("fresh");
        let p = &t.1;
        // Without this folder, the last steps fail after the programs are in place.
        fs::remove_dir(&p.menu).unwrap();
        assert!(p.install(&t.source("one"), true).is_err());
        assert!(!p.app.exists() && t.listed("DisplayName").is_none() && names(&p.desktop).is_empty());
    }

    #[test]
    fn a_late_failure_brings_the_old_version_back() {
        let t = Test::new("late");
        let p = &t.1;
        p.install(&t.source("one"), false).unwrap();
        fs::remove_dir_all(&p.menu).unwrap();
        assert!(p.install(&t.source("two"), false).is_err());
        assert_eq!(names(&p.app), [WATCHER, WINDOW]);
        assert_eq!(fs::read_to_string(p.app.join(WINDOW)).unwrap(), "one");
        assert!(t.listed("DisplayName").is_some());
    }

    #[test]
    fn an_interrupted_update_is_repaired() {
        let t = Test::new("cut");
        let p = &t.1;
        p.install(&t.source("one"), false).unwrap();
        // The power goes out between replacing the two programs, or before that.
        for swapped in [true, false] {
            fs::rename(p.app.join(WINDOW), p.app.join("fireknock.old")).unwrap();
            fs::write(p.app.join("fireknock-watcher.new"), "half").unwrap();
            if swapped {
                fs::write(p.app.join(WINDOW), "two").unwrap();
            }
            p.recover().unwrap();
            assert_eq!(names(&p.app), [WATCHER, WINDOW]);
            assert_eq!(fs::read_to_string(p.app.join(WINDOW)).unwrap(), "one");
        }
    }

    #[test]
    fn one_setup_at_a_time() {
        let t = Test::new("lock");
        let p = &t.1;
        let first = p.lock().unwrap();
        assert!(p.install(&t.source("one"), false).unwrap_err().contains("another window"));
        assert!(p.uninstall(false).unwrap_err().contains("another window"));
        assert!(!p.app.exists());
        drop(first);
        p.install(&t.source("one"), false).unwrap();
    }

    #[test]
    fn only_the_installed_program_is_ended() {
        let folder = tempfile::tempdir().unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\ping.exe");
        let start = |name: &str| {
            let exe = folder.path().join(name).join(WATCHER);
            fs::create_dir(exe.parent().unwrap()).unwrap();
            fs::copy(&system, &exe).unwrap();
            let child = Command::new(&exe).args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
            (exe, child)
        };
        let ((ours, mut a), (other, mut b)) = (start("ours"), start("other"));
        assert_eq!((running(&ours), running(&other)), (vec![a.id()], vec![b.id()]));
        end(&ours, Duration::from_millis(100));
        assert!(running(&ours).is_empty() && !a.wait().unwrap().success());
        assert_eq!(running(&other), [b.id()]);
        b.kill().unwrap();
        b.wait().unwrap();
    }
}
