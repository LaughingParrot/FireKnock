//! Background program and commands for Fortinet Auto Login.
mod diagnose;
mod watch;

use fortinet_core::config::{Config, Profile};
use fortinet_core::http::{Cookies, NetError};
use fortinet_core::login::{Outcome, log_in};
use fortinet_core::{credentials, net, vpn};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use fortinet_core::store::{Store, duration, now};

const HELP: &str = "\
Fortinet Auto Login

  add <name> <portal> <username>  Add a network, such as https://fw.example.edu:1003
  add bits <username>             Add BITS Pilani
  set-password <name>             Save the password in your system's password store
  trust <name>                    Look at a portal's certificate and approve it
  login <name>                    Log in once, now
  run                             Watch the connection and log in when needed
  stop                            Stop the watcher
  status                          Show what the watcher is doing
  diagnose                        Save a report about the portal, without logging in
  remove <name>                   Remove a network and its password
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // The window reads these codes, so keep them the same.
    if let ["login", name] = args[..] {
        return match Store::open().and_then(|s| login(&s, name)) {
            Ok(code) => ExitCode::from(code),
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
            let mut p: Profile = toml::from_str(include_str!("../../../presets/bits-pilani.toml")).map_err(|e| e.to_string())?;
            p.username = username.to_string();
            add(&store, p)
        }
        ["add", name, portal, username] => add(&store, Profile::new(name, portal, username)),
        ["set-password", name] => {
            let (_, p) = find(&store, name)?;
            let password = read_password(&p.name)?;
            if password.is_empty() {
                return Err("no password was entered".into());
            }
            credentials::save(&p, &password)?;
            store.request_login()?;
            println!("Password saved for {}.", p.name);
            Ok(())
        }
        ["trust", name] => trust(&store, name),
        ["run"] => watch::run(store),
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
        ["diagnose"] => {
            let mut config = store.config()?;
            if config.profiles.is_empty() {
                config.profiles.push(toml::from_str(include_str!("../../../presets/bits-pilani.toml")).map_err(|e| e.to_string())?);
            }
            let report = diagnose::report(&config);
            let path = format!("diagnose-{}.txt", now());
            std::fs::write(&path, &report).map_err(|e| format!("{path}: {e}"))?;
            println!("{report}\nSaved to {path}");
            Ok(())
        }
        ["remove", name] => {
            let (mut config, p) = find(&store, name)?;
            credentials::delete(&p)?;
            config.profiles.retain(|o| o.name != p.name);
            store.save_config(&config)?;
            println!("Removed {}.", p.name);
            Ok(())
        }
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

fn find(store: &Store, name: &str) -> Result<(Config, Profile), String> {
    let config = store.config()?;
    let p = config.profile(name).cloned().ok_or_else(|| format!("no network is named \"{name}\""))?;
    Ok((config, p))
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

fn trust(store: &Store, name: &str) -> Result<(), String> {
    let (mut config, p) = find(store, name)?;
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
    println!("Portal:      {}\nFingerprint: {fingerprint}\n\nApprove it only on the real network. If someone is imitating the portal,\nthey could read your password.", p.portal);
    print!("Type yes to approve: ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
    if answer.trim() != "yes" {
        return Err("not approved".into());
    }
    if let Some(saved) = config.profiles.iter_mut().find(|o| o.name == p.name) {
        saved.certificate = Some(fingerprint);
    }
    store.save_config(&config)?;
    println!("Approved.");
    Ok(())
}

/// Returns 0 if logged in, 10 if already online, 11 if rejected, 12 if unreachable
/// and 13 if the portal can't be used.
fn login(store: &Store, name: &str) -> Result<u8, String> {
    let (config, p) = find(store, name)?;
    let password = credentials::load(&p)?.ok_or("no password is saved. Use set-password first")?;
    let client = watch::client(&config);
    let link = match vpn::find_portal(&client, &config.check) {
        fortinet_core::login::Online::Yes => {
            println!("Already online.");
            return Ok(10);
        }
        fortinet_core::login::Online::Portal(l) => Some(l),
        _ => None,
    };
    let outcome = if vpn::connected(&net::adapters()).is_some() {
        let saved = store.memory().addresses.get(&p.portal).copied();
        vpn::log_in_past(&client, &config, &p, &password, link.as_ref(), saved)
    } else {
        log_in(&client, &config.check, &p, &password, link.as_ref())
    };
    let (code, text) = match outcome {
        Outcome::LoggedIn(_) => {
            vpn::remember(store, &p);
            (0, format!("Logged in to {}.", p.name))
        }
        Outcome::Rejected => (11, "The portal rejected your username or password.".into()),
        Outcome::Network(e) => (12, format!("Couldn't reach the portal: {e}.")),
        Outcome::Unsupported(e) | Outcome::Unexpected(e) | Outcome::NoForm(e) => (13, format!("Couldn't log in: {e}.")),
    };
    println!("{text}");
    Ok(code)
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
        println!("VPN: {v}, portal {}", s.direct.map_or("not checked", |d| if d { "can be reached" } else { "blocked" }));
    }
    if let Some(p) = s.profile {
        println!("Network: {p}");
    }
    if let Some(e) = s.expires_at.filter(|e| *e > now()) {
        println!("Next login: in about {}", duration(e - now()));
    }
}
