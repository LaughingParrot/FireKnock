//! The notification about an earlier crash, shown to a pretended user.
use fireknock_core::config::Config;
use fireknock_core::crash::{self, Crash};
use fireknock_core::store::{Store, now};
use fireknock_watcher::watch::{self, Host};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
struct User(Mutex<Vec<String>>);
impl Host for User {
    fn notify(&self, title: &str, text: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("{title}. {text}"));
        Ok(())
    }
    fn open_window(&self) {}
}

fn crashed(program: &str, message: &str, time: u64) -> Crash {
    Crash {
        kind: "panic".into(),
        time,
        program: program.into(),
        message: message.into(),
        place: message.into(),
        ..Crash::default()
    }
}

/// What the user is told while the watcher runs and `meanwhile` happens.
fn run(store: &Store, meanwhile: impl FnOnce()) -> Vec<String> {
    let user = User::default();
    std::thread::scope(|t| {
        let w = t.spawn(|| watch::run(store.clone(), &user));
        std::thread::sleep(Duration::from_millis(1500));
        meanwhile();
        std::thread::sleep(Duration::from_millis(2500));
        store.request_stop().unwrap();
        w.join().unwrap().unwrap();
    });
    user.0.into_inner().unwrap()
}

/// Answers at once. A closed port can take seconds to refuse, as in WSL.
fn check_website() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let _ = c.read(&mut [0; 2000]);
            let _ = c.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        }
    });
    url
}

#[test]
fn an_earlier_crash_is_mentioned_once() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store { dir: folder.path().to_path_buf() };
    let mut config = Config::default();
    config.check.url = check_website();
    store.save_config(&config).unwrap();

    crash::save(&store.dir, crashed("watcher", "a", now() - 9));
    let told = run(&store, || crash::save(&store.dir, crashed("window", "b", now())));
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(
        told[0].starts_with("Automatic login closed unexpectedly")
            && told[1].starts_with("The window closed unexpectedly")
    );
    assert!(told[0].contains("Nothing is sent by itself"));
    assert!(run(&store, || ()).is_empty(), "told again");

    // Turned off, it stays quiet, but the file is still written.
    config.problem_reports = false;
    store.save_config(&config).unwrap();
    assert!(run(&store, || crash::save(&store.dir, crashed("window", "c", now() + 1))).is_empty());
    assert_eq!(crash::all(&store.dir).len(), 3);
}
