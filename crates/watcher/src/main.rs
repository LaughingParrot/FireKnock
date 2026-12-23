//! Background program and commands for FireKnock.

use fireknock_core::config::Profile;
use fireknock_core::http::{Cookies, NetError};
use fireknock_core::store::{Store, duration, now};
use fireknock_core::{crash, health, log, report};
use fireknock_watcher::{commands, diagnose, watch};
use std::io::{IsTerminal, Write};
use std::process::{Command, ExitCode, Stdio};

const HELP: &str = "\
FireKnock

  add <name> <portal> <username>  Add a network, such as https://fw.example.edu:1003
  add bits <username>             Add BITS Pilani
  set-password <name>             Save the password in your system's password store
  trust <name>                    Look at a portal's certificate and approve it
  login <name>                    Log in once, now
  run                             Watch the connection and log in when needed
  stop                            Stop the watcher
  status                          Show what the watcher is doing
  health                          Show how each part of the app is doing
  log                             Show the last 50 lines of the log
  diagnose                        Save a report about the portal, without logging in
  remove <name>                   Remove a network and its password
  erase                           Delete every password, network, setting and log
";

struct Desktop;

impl watch::Host for Desktop {
    fn notify(&self, title: &str, text: &str) -> Result<(), String> {
        notify_rust::Notification::new()
            .appname("FireKnock")
            .summary(title)
            .body(text)
            .show()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn open_window(&self) {
        open_window();
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.first() != Some(&"run")
        && let Ok(s) = Store::open()
    {
        crash::catch(&s.dir, "command");
        log::set_detailed(s.config().is_ok_and(|c| c.detailed_log));
    }
    // The window reads these codes, so keep them the same.
    if let ["login", name] = args[..] {
        return match Store::open().and_then(|s| commands::login(&s, name)) {
            Ok((code, text)) => {
                println!("{text}");
                ExitCode::from(code)
            }
            Err(e) => {
                eprintln!("Error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match command(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn command(args: &[&str]) -> Result<(), String> {
    let store = Store::open()?;
    match args {
        ["add", "bits", username] => {
            let mut p: Profile =
                toml::from_str(include_str!("../../../presets/bits-pilani.toml")).map_err(|e| e.to_string())?;
            p.username = username.to_string();
            add(&store, p)
        }
        ["add", name, portal, username] => add(&store, Profile::new(name, portal, username)),
        ["set-password", name] => {
            let (_, p) = commands::find(&store, name)?;
            commands::set_password(&store, &p.name, &read_password(&p.name)?)?;
            println!("Password saved for {}.", p.name);
            Ok(())
        }
        ["trust", name] => trust(&store, name),
        ["run"] => watch::run(store, &Desktop),
        ["stop"] => {
            if !store.watcher_running() {
                return Err("the watcher isn't running".into());
            }
            store.request_stop()?;
            println!("Stopping.");
            Ok(())
        }
        ["status"] => {
            status(&store);
            Ok(())
        }
        ["health"] => {
            for (part, c) in health::load(&store.dir) {
                println!(
                    "{:<14} {:<10} for {:<12} {}",
                    part.name(),
                    format!("{:?}", c.health).to_lowercase(),
                    duration(now().saturating_sub(c.since)),
                    c.detail
                );
            }
            let waiting = report::pending(&store.dir).len();
            if waiting > 0 {
                println!("\n{waiting} unread crash or problem reports in {}", store.dir.join(crash::FOLDER).display());
            }
            Ok(())
        }
        ["log"] => {
            for e in log::recent(&store.dir, 50).iter().rev() {
                println!("{} {:<5} {}/{} {}", log::stamp(e.time), e.level.name(), e.program, e.part.name(), e.text);
            }
            Ok(())
        }
        ["diagnose"] => {
            let mut config = store.config()?;
            if config.profiles.is_empty() {
                config.profiles.push(
                    toml::from_str(include_str!("../../../presets/bits-pilani.toml")).map_err(|e| e.to_string())?,
                );
            }
            let report = diagnose::report(&config);
            let path = format!("diagnose-{}.txt", now());
            std::fs::write(&path, &report).map_err(|e| format!("{path}: {e}"))?;
            println!("{report}\nSaved to {path}");
            Ok(())
        }
        // For the window. Not listed in the help.
        ["forget", portal, username] => commands::forget(&store, portal, username),
        ["remove", name] => {
            commands::remove(&store, name)?;
            println!("Removed {name}.");
            Ok(())
        }
        ["erase"] => {
            if !confirmed(
                "This deletes every password, network, setting and log of FireKnock.\nType yes to delete them: ",
            )? {
                return Err("nothing was deleted".into());
            }
            commands::erase(&store)?;
            println!("Everything was deleted.");
            Ok(())
        }
        // For the window and the uninstaller, which have asked already.
        ["erase", "--yes"] => commands::erase(&store),
        [] | ["help" | "--help" | "-h"] => {
            print!("{HELP}");
            Ok(())
        }
        _ => Err(format!("unknown command\n\n{HELP}")),
    }
}

fn add(store: &Store, p: Profile) -> Result<(), String> {
    let mut config = store.config()?;
    println!("Your password for {} will be sent only to {}.", p.name, p.portal);
    let name = p.name.clone();
    config.profiles.push(p);
    store.save_config(&config)?;
    println!("Added. Next: set-password \"{name}\"");
    Ok(())
}

/// Never an argument, because other programs can see those.
fn read_password(name: &str) -> Result<String, String> {
    if std::io::stdin().is_terminal() {
        return rpassword::prompt_password(format!("Password for {name}: ")).map_err(|e| e.to_string());
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn confirmed(question: &str) -> Result<bool, String> {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
    Ok(answer.trim() == "yes")
}

fn trust(store: &Store, name: &str) -> Result<(), String> {
    let (mut config, p) = commands::find(store, name)?;
    let url = p.portal_url()?.join(&p.login_path).map_err(|e| e.to_string())?;
    let fingerprint = match watch::client(&config).get(&url, &mut Cookies::default()) {
        Ok(_) => {
            println!("This portal doesn't need approval.");
            return Ok(());
        }
        Err(NetError::Certificate { fingerprint, reason }) => {
            println!("Your system doesn't trust this certificate: {reason}");
            fingerprint
        }
        Err(e) => return Err(e.to_string()),
    };
    println!(
        "Portal:      {}\nFingerprint: {fingerprint}\n\nApprove it only on the real network. If someone is imitating the portal,\nthey could read your password.",
        p.portal
    );
    if !confirmed("Type yes to approve: ")? {
        return Err("not approved".into());
    }
    if let Some(saved) = config.profiles.iter_mut().find(|o| o.name == p.name) {
        saved.certificate = Some(fingerprint);
    }
    store.save_config(&config)?;
    println!("Approved.");
    Ok(())
}

fn status(store: &Store) {
    if !store.watcher_running() {
        println!("The watcher isn't running.");
        return;
    }
    let Some(s) = store.state() else {
        println!("Starting.");
        return;
    };
    println!("Status: {}", s.status);
    if !s.detail.is_empty() {
        println!("Detail: {}", s.detail);
    }
    if let Some(v) = s.vpn {
        println!(
            "VPN: {v}, portal {}",
            s.direct.map_or("not checked", |d| if d { "can be reached" } else { "blocked" })
        );
    }
    if let Some(p) = s.profile {
        println!("Network: {p}");
    }
    if let Some(e) = s.expires_at.filter(|e| *e > now()) {
        println!("Next login: in about {}", duration(e - now()));
    }
}

/// Opens the window next to this program, for problems only the user can fix.
fn open_window() {
    let Ok(here) = std::env::current_exe() else { return };
    let window = here.with_file_name(format!("fireknock{}", std::env::consts::EXE_SUFFIX));
    if window.exists() {
        // It outlives this program, so it must not hold on to its output.
        let _ = Command::new(window).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
}
