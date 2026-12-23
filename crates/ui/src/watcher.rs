//! Runs the watcher program that sits next to this one.
use auto_launch::{AutoLaunch, AutoLaunchBuilder, LinuxLaunchMode, MacOSLaunchMode, WindowsEnableMode};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn command() -> Result<Command, String> {
    // Tests point this at the program they built.
    let path = match std::env::var_os("FIREKNOCK_WATCHER") {
        Some(p) => PathBuf::from(p),
        None => std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(format!("fireknock-watcher{}", std::env::consts::EXE_SUFFIX)),
    };
    if !path.exists() {
        return Err(format!("{} is missing. Keep both programs in the same folder.", path.display()));
    }
    #[allow(unused_mut)]
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(command)
}

/// Starts watching. The watcher keeps running after this program ends.
pub fn start() -> Result<(), String> {
    command()?
        .arg("run")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Runs one command and returns its exit code and message.
fn ask(args: &[&str], input: &str) -> Result<(i32, String), String> {
    let mut child = command()?
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = if out.stdout.is_empty() { out.stderr } else { out.stdout };
    let text = String::from_utf8_lossy(&text).trim().trim_start_matches("Error: ").to_string();
    Ok((out.status.code().unwrap_or(1), text))
}

fn expect(result: (i32, String)) -> Result<(), String> {
    if result.0 == 0 { Ok(()) } else { Err(result.1) }
}

pub fn set_password(name: &str, password: &str) -> Result<(), String> {
    expect(ask(&["set-password", name], &format!("{password}\n"))?)
}

/// Deletes a password that no network uses any more.
pub fn forget(portal: &str, username: &str) -> Result<(), String> {
    expect(ask(&["forget", portal, username], "")?)
}

pub fn remove(name: &str) -> Result<(), String> {
    expect(ask(&["remove", name], "")?)
}

/// Turns off starting at sign-in and deletes everything the app has kept.
pub fn erase() -> Result<(), String> {
    set_autostart(false)?;
    expect(ask(&["erase", "--yes"], "")?)
}

/// Codes are listed at `login` in the watcher program.
pub fn login(name: &str) -> Result<(i32, String), String> {
    match ask(&["login", name], "")? {
        (1, e) => Err(e),
        other => Ok(other),
    }
}

/// Starts this program with `--background` at sign-in, which starts the watcher
/// without a console window.
fn launcher() -> Result<AutoLaunch, String> {
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    AutoLaunchBuilder::new()
        .set_app_name("FireKnock")
        .set_app_path(&path.to_string_lossy())
        .set_args(&["--background"])
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_linux_launch_mode(LinuxLaunchMode::XdgAutostart)
        .build()
        .map_err(|e| e.to_string())
}

pub fn autostart() -> bool {
    launcher().is_ok_and(|l| l.is_enabled().unwrap_or(false))
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    if on == autostart() {
        return Ok(());
    }
    let l = launcher()?;
    if on { l.enable() } else { l.disable() }.map_err(|e| format!("Couldn't change starting at sign-in: {e}"))
}

/// Opens a page in the user's browser.
pub fn open_link(link: &str) -> Result<(), String> {
    if !link.starts_with("https://") {
        return Err("not a web page".into());
    }
    // Tests read the link instead.
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os("FIREKNOCK_TEST_LINK") {
        return std::fs::write(file, link).map_err(|e| e.to_string());
    }
    webbrowser::open(link).map_err(|e| e.to_string())
}

/// The earlier Python version starts from a scheduled task. Two versions would
/// both log in.
pub fn old_version_starts() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let task = Command::new("schtasks")
            .args(["/query", "/tn", "Fortinet Auto Login", "/xml"])
            .creation_flags(0x0800_0000)
            .output();
        // The task's own setting comes last; a trigger can have one too.
        task.is_ok_and(|t| {
            t.status.success()
                && String::from_utf8_lossy(&t.stdout)
                    .split("<Settings>")
                    .nth(1)
                    .is_some_and(|s| !s.contains("<Enabled>false</Enabled>"))
        })
    }
    #[cfg(not(windows))]
    false
}
