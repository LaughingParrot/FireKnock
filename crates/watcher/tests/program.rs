//! Runs the real watcher program: wrong commands, damaged files, sudden ends and
//! portals that come and go. Each test has its own folder and fake portal.
use fireknock_core::crash;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Portal {
    online: AtomicBool,
    /// Drops every connection without an answer.
    down: AtomicBool,
    /// Takes a password, then never answers.
    stuck: AtomicBool,
    posts: AtomicU32,
    keepalives: AtomicU32,
    password: Mutex<String>,
}

impl Portal {
    fn start(password: &str) -> (Arc<Self>, String) {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let portal = Arc::new(Self { password: Mutex::new(password.into()), ..Self::default() });
        let (p, u) = (portal.clone(), url.clone());
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let (p, u) = (p.clone(), u.clone());
                std::thread::spawn(move || p.answer(c, &u));
            }
        });
        (portal, url)
    }

    fn answer(&self, mut c: std::net::TcpStream, url: &str) {
        let (mut raw, mut b) = (Vec::new(), [0; 8192]);
        while !raw.windows(4).any(|w| w == b"\r\n\r\n")
            || (raw.starts_with(b"POST") && !raw.windows(9).any(|w| w == b"password="))
        {
            match c.read(&mut b) {
                Ok(n) if n > 0 => raw.extend_from_slice(&b[..n]),
                _ => break,
            }
        }
        let request = String::from_utf8_lossy(&raw).into_owned();
        if self.down.load(SeqCst) {
            return;
        }
        let form = "<form action=/><input type=hidden name=magic value=t0ken><input name=username><input type=password name=password></form>";
        let body = if request.starts_with("GET /check") {
            if self.online.load(SeqCst) {
                let _ = c.write_all(b"HTTP/1.1 204 No Content\r\n\r\n");
                return;
            }
            format!("<script>location=\"{url}/fgtauth?t0ken\"</script>")
        } else if request.starts_with("GET /keepalive?") {
            self.keepalives.fetch_add(1, SeqCst);
            self.online.store(true, SeqCst);
            "ok".into()
        } else if request.starts_with("POST") {
            self.posts.fetch_add(1, SeqCst);
            if self.stuck.load(SeqCst) {
                std::thread::sleep(Duration::from_secs(30));
                return;
            }
            if request.ends_with(&format!("password={}", self.password.lock().unwrap())) {
                format!("<script>location=\"{url}/keepalive?s3cret\"</script>")
            } else {
                format!("authentication failed{form}")
            }
        } else {
            form.into()
        };
        let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
    }
}

/// One folder with the program in it. The program is copied, so that it can't
/// find the window next to it and open it on the screen.
struct App {
    folder: tempfile::TempDir,
    program: PathBuf,
    running: Vec<Child>,
}

impl App {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join(format!("alone{}", std::env::consts::EXE_SUFFIX));
        // A program started by another test could still hold a file that this one
        // writes, and then Linux refuses to start it. So cp writes it there.
        if cfg!(unix) {
            assert!(
                Command::new("cp")
                    .arg(env!("CARGO_BIN_EXE_fireknock-watcher"))
                    .arg(&program)
                    .status()
                    .unwrap()
                    .success()
            );
        } else {
            std::fs::copy(env!("CARGO_BIN_EXE_fireknock-watcher"), &program).unwrap();
        }
        std::fs::create_dir(folder.path().join("data")).unwrap();
        Self { folder, program, running: vec![] }
    }
    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join("data").join(name)
    }
    fn read(&self, name: &str) -> String {
        String::from_utf8_lossy(&std::fs::read(self.file(name)).unwrap_or_default()).into_owned()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(&self.program);
        c.args(args).env("FIREKNOCK_DIR", self.folder.path().join("data")).current_dir(self.folder.path());
        c
    }
    fn say(&self, args: &[&str], input: &str) -> (i32, String) {
        let mut child =
            self.command(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&stdout).into_owned() + &String::from_utf8_lossy(&stderr);
        assert!(!text.contains("panicked"), "{args:?} crashed: {text}");
        (status.code().unwrap_or(-1), text)
    }
    fn settings(&self, url: &str, more: &str) {
        let text = format!(
            "notifications = false\n[check]\nurl = \"{url}/check\"\n[timing]\ncheck_seconds = 5\nretry_seconds = [1]\ntimeout_seconds = 2\n[[profiles]]\nname = \"Test\"\nportal = \"{url}\"\nusername = \"crash-test-user\"\nallow_http = true\n{more}"
        );
        std::fs::write(self.file("config.toml"), text).unwrap();
    }
    fn start(&mut self) {
        let errors =
            std::fs::File::options().create(true).append(true).open(self.folder.path().join("errors.txt")).unwrap();
        let child = self.command(&["run"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(errors).spawn().unwrap();
        self.running.push(child);
    }
    fn start_to_crash(&mut self, how: &str) {
        let errors = std::fs::File::create(self.folder.path().join("expected.txt")).unwrap();
        let child = self
            .command(&["run"])
            .env("FIREKNOCK_TEST_CRASH", how)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(errors)
            .spawn()
            .unwrap();
        self.running.push(child);
    }
    /// Ends the watcher the way a crash or the Task Manager does.
    fn kill(&mut self) {
        for mut c in self.running.drain(..) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    fn alive(&mut self) -> usize {
        self.running.iter_mut().filter_map(|c| c.try_wait().unwrap().is_none().then_some(())).count()
    }
    fn wait_for_the_end(&mut self) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.alive() > 0 {
            assert!(Instant::now() < end, "the crashed program still runs");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    fn status(&self) -> String {
        self.read("state.json")
            .lines()
            .find_map(|l| l.trim().strip_prefix("\"status\": \""))
            .unwrap_or_default()
            .trim_end_matches("\",")
            .to_string()
    }
    #[track_caller]
    fn wait(&self, what: &str, ready: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !ready() {
            assert!(
                Instant::now() < end,
                "waited too long for {what}. Status: {}. Log:\n{}",
                self.read("state.json"),
                self.read("app.log")
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.kill();
        let errors = std::fs::read_to_string(self.folder.path().join("errors.txt")).unwrap_or_default();
        // Remove saved passwords, even when the settings were damaged on purpose.
        if let Some(url) = self.read("cleanup").lines().next() {
            self.settings(url, "");
            let _ = self.command(&["remove", "Test"]).output();
        }
        if !std::thread::panicking() {
            assert!(!errors.contains("panicked"), "the watcher crashed: {errors}");
        }
    }
}

/// A folder with a network and its saved password, ready to run.
#[cfg(windows)]
fn ready(more: &str) -> (App, Arc<Portal>, String) {
    let (portal, url) = Portal::start("right");
    let app = App::new();
    std::fs::write(app.file("cleanup"), &url).unwrap();
    app.settings(&url, more);
    assert_eq!(app.say(&["set-password", "Test"], "right\n").0, 0);
    (app, portal, url)
}

#[test]
fn wrong_commands_are_explained() {
    let app = App::new();
    for args in [
        &["fly"][..],
        &["add"],
        &["add", "x"],
        &["add", "a", "b", "c", "d"],
        &["set-password"],
        &["login"],
        &["run", "now"],
        &[""],
        &["--version"],
    ] {
        let (code, text) = app.say(args, "");
        assert!(code == 1 && text.contains("unknown command"), "{args:?}: {code} {text}");
    }
    for (args, want) in [
        (&["set-password", "Nobody"][..], "no network is named"),
        (&["login", "Nobody"], "no network is named"),
        (&["remove", "Nobody"], "no network is named"),
        (&["trust", "Nobody"], "no network is named"),
        (&["stop"], "isn't running"),
        (&["add", "A", "nonsense", "u"], "portal address"),
        (&["add", "A", "http://fw", "u"], "not encrypted"),
        (&["add", "", "https://fw", "u"], "needs a name"),
    ] {
        let (code, text) = app.say(args, "");
        assert!(code == 1 && text.contains(want), "{args:?}: {code} {text}");
    }
    assert!(!app.file("config.toml").exists(), "a refused network was saved");
    assert_eq!(app.say(&[], "").0, 0);
    assert!(app.say(&["status"], "").1.contains("isn't running"));
    assert_eq!(app.say(&["add", "Café 😀", "https://fw.example", "u"], "").0, 0);
    assert!(app.say(&["add", "CAFÉ 😀", "https://fw.example", "u"], "").1.contains("used twice"));
    assert!(app.say(&["set-password", "Café 😀"], "\n").1.contains("no password was entered"));
    assert!(app.say(&["set-password", "Café 😀"], "").1.contains("no password was entered"));
    // Without a password store, the network goes and the problem is explained.
    let (code, text) = app.say(&["remove", "café 😀"], "");
    assert!(code == 0 || text.contains("was removed, but its password"), "{text}");
    assert!(!app.read("config.toml").contains("Café"));
}

#[test]
fn damaged_settings_are_kept_and_explained() {
    let app = App::new();
    std::fs::write(app.file("config.toml"), "[[profiles]]\nname = ").unwrap();
    for args in [&["run"][..], &["login", "Test"], &["add", "A", "https://fw", "u"], &["remove", "Test"], &["diagnose"]]
    {
        let (code, text) = app.say(args, "");
        assert!(code == 1 && text.contains("config.toml") && text.contains("line 2"), "{args:?}: {code} {text}");
    }
    assert_eq!(app.read("config.toml"), "[[profiles]]\nname = ", "the damaged file was overwritten");
}

#[test]
fn every_kind_of_crash_leaves_a_file() {
    let (_portal, url) = Portal::start("right");
    std::thread::scope(|t| {
        for (how, kind, place, message) in [
            ("panic", "panic", "crash.rs:", "index out of bounds"),
            ("fault", "fault", "", "memory it doesn't own"),
            ("overflow", "fault", "", if cfg!(windows) { "ran out of stack" } else { "" }),
            ("freeze", "freeze", "asking http", "no sign of life"),
        ] {
            let url = &url;
            t.spawn(move || {
                let mut app = App::new();
                app.settings(url, "enabled = false\n");
                app.start_to_crash(how);
                let data = app.folder.path().join("data");
                app.wait("the crash file", || !crash::all(&data).is_empty());
                if how != "freeze" {
                    app.wait_for_the_end();
                }
                let all = crash::all(&data);
                assert_eq!(all.len(), 1, "{how}: {all:?}");
                let c = &all[0];
                assert_eq!(
                    (c.kind.as_str(), c.program.as_str(), c.version.as_str()),
                    (kind, "watcher", env!("CARGO_PKG_VERSION")),
                    "{how}: {c:?}"
                );
                assert!(c.place.contains(place) && c.message.contains(message) && !c.system.is_empty(), "{how}: {c:?}");
                assert!(c.time.abs_diff(fireknock_core::store::now()) < 60, "{how}: {c:?}");
                assert!(how == "freeze" || c.trace.lines().count() > 3, "{how}: {c:?}");
                // The next start is normal, and the crash waits for the user.
                app.kill();
                app.start();
                app.wait("a normal start", || app.read("app.log").matches("started version").count() == 2);
                assert!(app.say(&["health"], "").1.contains("1 unread crash"));
                app.kill();
            });
        }
    });
}

#[test]
fn health_and_log_can_be_read() {
    let (portal, url) = Portal::start("right");
    let mut app = App::new();
    app.settings(&url, "enabled = false\n");
    let text = app.read("config.toml");
    std::fs::write(app.file("config.toml"), format!("detailed_log = true\n{text}")).unwrap();
    app.start();
    app.wait("the health", || app.read("health.json").contains("isn't in your networks"));
    let (_, health) = app.say(&["health"], "");
    for (part, state) in [
        ("app", "good"),
        ("settings", "good"),
        ("internet", "attention"),
        ("portal", "attention"),
        ("storage", "good"),
        ("notifications", "idle"),
    ] {
        assert!(
            health.lines().any(|l| l.split_whitespace().take(2).eq([part, state])),
            "{part} isn't {state} in {health}"
        );
    }
    let (_, log) = app.say(&["log"], "");
    assert!(log.contains("started version") && log.contains("GET http://127") && !log.contains("t0ken"), "{log}");
    // A new theme changes nothing for logins, so it causes no new check.
    portal.online.store(true, SeqCst);
    app.wait("the change", || app.status() == "online");
    std::fs::write(app.file("config.toml"), format!("theme = \"dark\"\n{text}")).unwrap();
    app.wait("the reload", || app.read("app.log").contains("settings reloaded"));
    assert!(!app.read("app.log").contains("crash"));
}

#[test]
fn no_password_is_asked_for_once() {
    let (portal, url) = Portal::start("right");
    let mut app = App::new();
    app.settings(&url, "");
    app.start();
    app.wait("the question", || app.status() == "needs password");
    assert_eq!(portal.posts.load(SeqCst), 0);
    assert_eq!(app.alive(), 1);
}

#[test]
fn starting_many_times_leaves_one_watcher() {
    let (_portal, url) = Portal::start("right");
    let mut app = App::new();
    app.settings(&url, "enabled = false\n");
    for _ in 0..8 {
        app.start();
    }
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(app.alive(), 1);
    assert_eq!(app.read("app.log").matches("started version").count(), 1);
    assert_eq!(app.say(&["stop"], "").0, 0);
    let end = Instant::now() + Duration::from_secs(6);
    while app.alive() > 0 {
        assert!(Instant::now() < end, "didn't stop");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_page_that_belongs_to_no_network_gets_nothing() {
    let (portal, url) = Portal::start("right");
    let mut app = App::new();
    app.settings(&url, "enabled = false\n");
    app.start();
    app.wait("the notice", || app.status() == "unknown portal");
    assert_eq!(portal.posts.load(SeqCst), 0);
}

#[test]
fn the_report_holds_no_secrets() {
    let (_portal, url) = Portal::start("right");
    let app = App::new();
    app.settings(&url, "");
    let (code, text) = app.say(&["diagnose"], "");
    assert!(code == 0 && text.contains("Fortinet login form"), "{text}");
    for secret in ["crash-test-user", "t0ken"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[cfg(windows)]
#[test]
fn killed_again_and_again() {
    let (mut app, portal, _) = ready("");
    for i in 0..8 {
        portal.online.store(false, SeqCst);
        let logins = portal.keepalives.load(SeqCst);
        app.start();
        if i % 2 == 0 {
            app.wait("a login after a crash", || portal.keepalives.load(SeqCst) > logins);
        } else {
            std::thread::sleep(Duration::from_millis(37 * i)); // at any point of its work
        }
        app.kill();
        assert!(app.say(&["status"], "").1.contains("isn't running"));
    }
    portal.online.store(false, SeqCst);
    app.start();
    app.wait("a login in the end", || app.status() == "online" && portal.online.load(SeqCst));
}

#[cfg(windows)]
#[test]
fn killed_while_sending_the_password() {
    let (mut app, portal, _) = ready("");
    portal.stuck.store(true, SeqCst);
    app.start();
    app.wait("the password", || portal.posts.load(SeqCst) == 1);
    app.kill();
    portal.stuck.store(false, SeqCst);
    app.start();
    app.wait("a login", || app.status() == "online");
}

#[cfg(windows)]
#[test]
fn damaged_files_do_not_stop_logins() {
    let (mut app, portal, _) = ready("");
    let most = u64::MAX;
    for (state, vpn, request) in [
        ("{", "[]", "x"),
        ("\0\0\0", "{\"vpns\":5}", ""),
        (&format!("{{\"status\":\"online\",\"expires_at\":{most},\"logged_in_at\":{most}}}"), "", "{}"),
    ] {
        portal.online.store(false, SeqCst);
        for (file, text) in [("state.json", state), ("vpn.json", vpn), ("vpn-request", request)] {
            std::fs::write(app.file(file), text).unwrap();
        }
        app.start();
        app.wait("a login", || portal.online.load(SeqCst) && app.status() == "online");
        app.kill();
    }
    // Still online, so no new login replaces the impossible times.
    std::fs::write(
        app.file("state.json"),
        format!("{{\"status\":\"\",\"expires_at\":{most},\"logged_in_at\":{most}}}"),
    )
    .unwrap();
    app.start();
    app.wait("a normal start", || app.status() == "online");
    assert!(!app.read("state.json").contains(&most.to_string()));
}

#[cfg(windows)]
#[test]
fn a_restart_remembers_the_session() {
    let (mut app, portal, _) = ready("");
    app.start();
    app.wait("a login", || app.status() == "online");
    let expires =
        |app: &App| app.read("state.json").lines().find(|l| l.contains("expires_at")).unwrap_or_default().to_string();
    let before = expires(&app);
    app.kill();
    app.start();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(expires(&app), before);
    assert_eq!(portal.posts.load(SeqCst), 1, "logged in again although still online");
}

#[cfg(windows)]
#[test]
fn a_portal_that_goes_away_and_returns() {
    let (mut app, portal, _) = ready("");
    app.start();
    app.wait("a login", || app.status() == "online");
    for _ in 0..2 {
        portal.down.store(true, SeqCst);
        app.wait("the loss", || app.status() == "offline");
        portal.online.store(false, SeqCst);
        portal.down.store(false, SeqCst);
        app.wait("a new login", || app.status() == "online" && portal.online.load(SeqCst));
    }
    assert_eq!(portal.posts.load(SeqCst), 3);
}

#[cfg(windows)]
#[test]
fn settings_that_change_while_running() {
    let (mut app, portal, url) = ready("");
    app.start();
    app.wait("a login", || app.status() == "online");
    // Broken, then deleted, then good again.
    std::fs::write(app.file("config.toml"), "oops = [").unwrap();
    app.wait("the complaint", || app.read("app.log").contains("kept the previous settings"));
    portal.online.store(false, SeqCst);
    app.wait("a login with the previous settings", || portal.online.load(SeqCst));
    std::fs::remove_file(app.file("config.toml")).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    app.settings(&url, "");
    portal.online.store(false, SeqCst);
    app.wait("a login after the repair", || portal.online.load(SeqCst));
    assert_eq!(app.alive(), 1);
}

#[cfg(windows)]
#[test]
fn unusual_passwords() {
    let (app, portal, _) = ready("");
    // What a form sends for each password.
    for (password, sent) in [
        ("a", "a"),
        (" space both ends ", "+space+both+ends+"),
        ("&=%+?#", "%26%3D%25%2B%3F%23"),
        ("पासवर्ड😀", "%E0%A4%AA%E0%A4%BE%E0%A4%B8%E0%A4%B5%E0%A4%B0%E0%A5%8D%E0%A4%A1%F0%9F%98%80"),
        ("\"quoted\\'", "%22quoted%5C%27"),
    ] {
        *portal.password.lock().unwrap() = sent.into();
        portal.online.store(false, SeqCst);
        assert_eq!(app.say(&["set-password", "Test"], &format!("{password}\r\n")).0, 0);
        assert_eq!(app.say(&["login", "Test"], "").0, 0, "{password}");
    }
    assert_eq!(app.say(&["login", "Test"], "").0, 10, "already online");
    let (code, text) = app.say(&["set-password", "Test"], &"x".repeat(100_000));
    assert!(code == 1 && text.contains("password store"), "{code} {text}");
    portal.online.store(false, SeqCst);
    assert_eq!(app.say(&["login", "Test"], "").0, 0, "a refused password replaced the good one");
}

#[cfg(windows)]
#[test]
fn networks_with_the_same_login_share_a_password() {
    let (app, portal, url) = ready("");
    let more = format!(
        "[[profiles]]\nname = \"Twin\"\nportal = \"{url}\"\nusername = \"crash-test-user\"\nallow_http = true\n"
    );
    app.settings(&url, &more);
    assert_eq!(app.say(&["remove", "Twin"], "").0, 0);
    assert_eq!(app.say(&["login", "Test"], "").0, 0, "removing one network took the other's password");
    // A password still in use isn't forgotten, and an unused one is.
    assert_eq!(app.say(&["forget", &url, "crash-test-user"], "").0, 0);
    portal.online.store(false, SeqCst);
    assert_eq!(app.say(&["login", "Test"], "").0, 0);
    app.settings("http://127.0.0.1:9", "");
    assert_eq!(app.say(&["forget", &url, "crash-test-user"], "").0, 0);
    app.settings(&url, "");
    assert!(app.say(&["login", "Test"], "").1.contains("no password is saved"));
}

#[cfg(windows)]
#[test]
fn erasing_leaves_nothing() {
    let (mut app, _portal, url) = ready("");
    app.start();
    app.wait("a login", || app.status() == "online");
    for no in ["", "no\n", "y\n"] {
        let (code, text) = app.say(&["erase"], no);
        assert!(code == 1 && text.contains("nothing was deleted"), "{code} {text}");
    }
    assert!(app.alive() == 1 && app.file("config.toml").exists());
    let (code, text) = app.say(&["erase"], "yes\n");
    assert!(code == 0 && text.contains("Everything was deleted"), "{code} {text}");
    app.wait_for_the_end();
    // The test's own file is the only one that isn't the app's.
    let left: Vec<_> = std::fs::read_dir(app.file("")).unwrap().map(|f| f.unwrap().file_name()).collect();
    assert_eq!(left, ["cleanup"]);
    app.settings(&url, "");
    assert!(app.say(&["login", "Test"], "").1.contains("no password is saved"));
}

/// Without the list of networks, nobody can know which passwords to delete.
#[test]
fn erasing_damaged_settings_says_what_may_remain() {
    let app = App::new();
    std::fs::write(app.file("config.toml"), "[[profiles").unwrap();
    let (code, text) = app.say(&["erase", "--yes"], "");
    assert!(code == 1 && text.contains("saved passwords may remain"), "{code} {text}");
    assert!(!app.file("").exists());
}

#[cfg(windows)]
#[test]
fn keepalives_are_sent_when_asked_for() {
    let (mut app, portal, _) = ready("keepalive_minutes = 1\n");
    app.start();
    app.wait("a login", || app.status() == "online");
    let end = Instant::now() + Duration::from_secs(75);
    while portal.keepalives.load(SeqCst) < 2 {
        assert!(Instant::now() < end, "no keepalive came");
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(portal.posts.load(SeqCst), 1);
}

/// Usernames and logs are nobody else's business.
#[cfg(unix)]
#[test]
fn other_accounts_cannot_read_the_folder() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new();
    std::fs::set_permissions(app.folder.path().join("data"), std::fs::Permissions::from_mode(0o755)).unwrap();
    app.say(&["status"], "");
    let mode = std::fs::metadata(app.folder.path().join("data")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}
