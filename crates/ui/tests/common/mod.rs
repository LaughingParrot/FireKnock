//! A fake portal, and ways to press the window's buttons.
#![allow(dead_code)] // not every test uses all of it
use fortinet_ui::AppWindow;
use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::Cell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A portal and check website in one. While `hidden`, the check gets no answer,
/// as when a VPN lets nothing out.
pub fn portal(online: Arc<AtomicBool>, hidden: Arc<AtomicBool>, password: Arc<Mutex<&'static str>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let u = url.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut raw = Vec::new();
            let mut b = [0; 4096];
            // Headers and body can arrive separately.
            while !raw.windows(4).any(|w| w == b"\r\n\r\n")
                || (raw.starts_with(b"POST") && !raw.windows(9).any(|w| w == b"password="))
            {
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
                if hidden.load(Ordering::SeqCst) {
                    continue;
                }
                format!("<script>location=\"{u}/fgtauth?ab\"</script>")
            } else if request.starts_with("GET /keepalive?") {
                online.store(true, Ordering::SeqCst);
                "ok".into()
            } else if request.starts_with("POST")
                && request.ends_with(&format!("password={}", password.lock().unwrap()))
            {
                format!("<script>location=\"{u}/keepalive?77\"</script>")
            } else {
                form.into()
            };
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    url
}

/// Runs the window until `ready`, or fails after 20 seconds.
pub fn wait(ui: &AppWindow, what: &str, ready: impl Fn(&AppWindow) -> bool + 'static) {
    let (timer, weak, end) = (Timer::default(), ui.as_weak(), Instant::now() + Duration::from_secs(20));
    let met = Rc::new(Cell::new(false));
    let m = met.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(20), move || {
        m.set(m.get() || ready(&weak.unwrap()));
        if m.get() || Instant::now() > end {
            slint::quit_event_loop().unwrap();
        }
    });
    // A quit left over from an earlier wait can end the loop too soon.
    while !met.get() && Instant::now() < end {
        slint::run_event_loop_until_quit().unwrap();
    }
    assert!(
        met.get(),
        "waited too long for: {what}. Error shown: \"{}\". Status: {:?}",
        ui.get_error(),
        ui.get_status()
    );
}

/// The buttons and tabs with this label. The text inside a button has the
/// same label, so it's left out.
pub fn controls(ui: &AppWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| matches!(e.accessible_role(), Some(AccessibleRole::Button | AccessibleRole::Tab)))
        .collect()
}

pub fn press(ui: &AppWindow, label: &str) {
    let name = label.to_string();
    // A new page's buttons exist only after the window has updated.
    wait(ui, label, move |ui| controls(ui, &name).len() == 1);
    controls(ui, label)[0].invoke_accessible_default_action();
}

/// Stops the watcher and removes the saved password, even if the test fails.
pub struct Cleanup(pub String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for args in [&["stop"][..], &["remove", "Test"], &["remove", "Renamed"]] {
            let _ = Command::new(&self.0).args(args).output();
        }
        std::thread::sleep(Duration::from_secs(3)); // it notices within 2 seconds
    }
}

/// Builds the watcher and points it and the window at `folder`.
pub fn prepare(folder: &std::path::Path) -> String {
    let built = Command::new(env!("CARGO")).args(["build", "-q", "-p", "fortinet-watcher"]).status().unwrap();
    assert!(built.success());
    let watcher = format!("{}/../../target/debug/fortinet-watcher.exe", env!("CARGO_MANIFEST_DIR"));
    // SAFETY: each test program has one test, and no other thread runs yet.
    unsafe {
        std::env::set_var("FORTINET_WATCHER", &watcher);
        std::env::set_var("FORTINET_AUTO_LOGIN_DIR", folder);
    }
    watcher
}

/// Held as the open window does, so the watcher brings the tested window
/// forward instead of opening another on the screen.
pub fn hold_window_lock(folder: &std::path::Path) -> std::fs::File {
    let lock = std::fs::File::create(folder.join("window.lock")).unwrap();
    lock.try_lock().unwrap();
    lock
}
