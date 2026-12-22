//! Presses the window's buttons, with the real watcher program and a fake portal.
//! It uses the Windows password store and removes what it saved.
#![cfg(windows)]
use fortinet_core::config::Config;
use fortinet_core::store::Store;
use fortinet_ui::{AppWindow, Step, Tab, connect};
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Timer, TimerMode};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn portal(online: Arc<AtomicBool>, password: Arc<Mutex<&'static str>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let u = url.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut raw = Vec::new();
            let mut b = [0; 4096];
            // Headers and body can arrive separately.
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") || (raw.starts_with(b"POST") && !raw.windows(9).any(|w| w == b"password=")) {
                match c.read(&mut b) {
                    Ok(n) if n > 0 => raw.extend_from_slice(&b[..n]),
                    _ => break,
                }
            }
            let request = String::from_utf8_lossy(&raw).into_owned();
            let form = "<form action=/><input type=hidden name=magic value=ab><input name=username><input type=password name=password></form>";
            let body = if request.starts_with("GET /check") {
                if online.load(Ordering::SeqCst) {
                    let _ = c.write_all(b"HTTP/1.1 204 No Content\r\n\r\n");
                    continue;
                }
                format!("<script>location=\"{u}/fgtauth?ab\"</script>")
            } else if request.starts_with("GET /keepalive?") {
                online.store(true, Ordering::SeqCst);
                "ok".into()
            } else if request.starts_with("POST") && request.ends_with(&format!("password={}", password.lock().unwrap())) {
                format!("<script>location=\"{u}/keepalive?77\"</script>")
            } else {
                form.into()
            };
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    url
}

/// Runs the window until `ready`, or fails after 15 seconds.
fn wait(ui: &AppWindow, what: &str, ready: impl Fn(&AppWindow) -> bool + 'static) {
    let (timer, weak, end) = (Timer::default(), ui.as_weak(), Instant::now() + Duration::from_secs(15));
    timer.start(TimerMode::Repeated, Duration::from_millis(20), move || {
        if ready(&weak.unwrap()) || Instant::now() > end {
            slint::quit_event_loop().unwrap();
        }
    });
    slint::run_event_loop_until_quit().unwrap();
    assert!(Instant::now() < end, "waited too long for: {what}. Error shown: \"{}\"", ui.get_error());
}

/// The buttons and tabs with this label. The text inside a button has the
/// same label, so it's left out.
fn controls(ui: &AppWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| matches!(e.accessible_role(), Some(AccessibleRole::Button | AccessibleRole::Tab)))
        .collect()
}

fn press(ui: &AppWindow, label: &str) {
    let name = label.to_string();
    // A new page's buttons exist only after the window has updated.
    wait(ui, label, move |ui| controls(ui, &name).len() == 1);
    controls(ui, label)[0].invoke_accessible_default_action();
}

/// Stops the watcher and removes the saved password, even if the test fails.
struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for args in [&["stop"][..], &["remove", "Test"], &["remove", "Renamed"]] {
            let _ = Command::new(&self.0).args(args).output();
        }
        std::thread::sleep(Duration::from_secs(3)); // it notices within 2 seconds
    }
}

#[test]
fn from_first_run_to_a_changed_password() {
    let built = Command::new(env!("CARGO")).args(["build", "-q", "-p", "fortinet-watcher"]).status().unwrap();
    assert!(built.success());
    let watcher = format!("{}/../../target/debug/fortinet-watcher.exe", env!("CARGO_MANIFEST_DIR"));
    let folder = tempfile::tempdir().unwrap();
    // SAFETY: this is the only test in this program, and no other thread runs yet.
    unsafe {
        std::env::set_var("FORTINET_WATCHER", &watcher);
        std::env::set_var("FORTINET_AUTO_LOGIN_DIR", folder.path());
    }
    let _cleanup = Cleanup(watcher);
    let online = Arc::new(AtomicBool::new(false));
    let password = Arc::new(Mutex::new("right-one"));
    let url = portal(online.clone(), password.clone());
    let store = Store::open().unwrap();
    // Held as the open window does, so the watcher brings this one forward
    // instead of opening another on the screen.
    let window_lock = std::fs::File::create(folder.path().join("window.lock")).unwrap();
    window_lock.try_lock().unwrap();
    let mut config = Config { notifications: false, ..Config::default() };
    config.check.url = format!("{url}/check");
    config.timing.check_seconds = 5;
    store.save_config(&config).unwrap();

    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let _timer = connect(&ui, store.clone());
    ui.show().unwrap();
    // Buttons outside the window can't be found, so make it tall.
    ui.window().set_size(slint::LogicalSize::new(940.0, 2000.0));
    assert_eq!(ui.get_tab(), Tab::Setup, "a first run opens the setup");

    press(&ui, "Detect my portal");
    wait(&ui, "the portal", |ui| ui.get_step() == Step::Confirm);
    assert_eq!(ui.get_found().portal, url);
    assert!(ui.get_found().warning.contains("isn't encrypted"));
    press(&ui, "Use it anyway");

    let mut found = ui.get_found();
    found.name = "Test".into();
    ui.set_found(found);
    ui.set_username("ui-test-user".into());
    ui.set_password("wrong-one".into());
    press(&ui, "Test login");
    wait(&ui, "the rejection", |ui| ui.get_step() == Step::SignIn);
    assert!(ui.get_error().contains("rejected"), "{}", ui.get_error());
    assert!(!store.config().unwrap().profiles[0].enabled, "an untested network is on");

    ui.set_password("right-one".into());
    press(&ui, "Test login");
    wait(&ui, "the login", |ui| ui.get_step() == Step::Done);
    assert_eq!(ui.get_done_title(), "Login works");
    assert_eq!(ui.get_password(), "", "the window kept the password");
    assert!(online.load(Ordering::SeqCst));

    ui.set_autostart(false); // leave this computer's sign-in items alone
    press(&ui, "Finish");
    wait(&ui, "the watcher", |ui| ui.get_status().line == "Online");

    online.store(false, Ordering::SeqCst);
    wait(&ui, "a new login after expiry", |ui| ui.get_status().left > 0.9);

    press(&ui, "Pause");
    wait(&ui, "the pause", |ui| ui.get_status().paused);
    press(&ui, "Resume");
    wait(&ui, "the end of the pause", |ui| ui.get_status().line == "Online");

    ui.hide().unwrap();
    *password.lock().unwrap() = "changed-one";
    online.store(false, Ordering::SeqCst);
    wait(&ui, "the password question", |ui| ui.get_status().needs_password);
    wait(&ui, "the window to come forward", |ui| ui.window().is_visible());
    ui.invoke_save_password("changed-one".into());
    wait(&ui, "a login with the new password", |ui| ui.get_status().line == "Online");
    assert!(online.load(Ordering::SeqCst));

    // Moving the network must not carry the password along.
    press(&ui, "Networks");
    press(&ui, "Edit Test");
    let mut form = ui.get_network();
    form.username = "someone-else".into();
    ui.set_network(form);
    press(&ui, "Save");
    assert!(ui.get_error().contains("password again"));
    assert_eq!(store.config().unwrap().profiles[0].username, "ui-test-user");
    let mut form = ui.get_network();
    (form.username, form.name) = ("ui-test-user".into(), "Renamed".into());
    ui.set_network(form);
    press(&ui, "Save");
    assert_eq!((ui.get_tab(), ui.get_error().as_str()), (Tab::Networks, ""));
    assert_eq!(store.config().unwrap().profiles[0].name, "Renamed");

    press(&ui, "Edit Renamed");
    press(&ui, "Remove network");
    assert!(store.config().unwrap().profiles.is_empty());
}
