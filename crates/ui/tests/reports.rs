//! Crash reports, feedback, the look, and saying no to the first question.
#![cfg(windows)]
mod common;

use common::*;
use fortinet_core::config::{Config, Profile, Theme as Choice};
use fortinet_core::crash::{self, Crash};
use fortinet_core::report;
use fortinet_core::store::{Store, now};
use fortinet_ui::{AppWindow, Kind, Look, Mark, Tab, Theme, connect};
use slint::{ComponentHandle, Model};

fn crashed(message: &str) -> Crash {
    Crash {
        kind: "panic".into(),
        time: now(),
        program: "watcher".into(),
        message: message.into(),
        place: format!("{message}.rs:1:1"),
        trace: "0: a\n1: b".into(),
        ..Crash::default()
    }
}

#[test]
fn the_user_decides_about_everything_that_is_sent() {
    let folder = tempfile::tempdir().unwrap();
    let watcher = prepare(folder.path());
    let link = folder.path().join("link");
    // SAFETY: this is the only test in this program, and no other thread runs yet.
    unsafe { std::env::set_var("FORTINET_TEST_LINK", &link) };
    let _cleanup = Cleanup(watcher);
    let store = Store::open().unwrap();
    let mut p = Profile::new("Hostel", "https://fw.private.example:1003", "f2023xyz");
    p.enabled = false;
    store.save_config(&Config { notifications: false, profiles: vec![p], ..Config::default() }).unwrap();
    crash::save(&store.dir, crashed("no answer from fw.private.example for f2023xyz"));
    // What GitHub's page would show, as (title, text).
    let opened = || {
        let url = url::Url::parse(&std::fs::read_to_string(&link).unwrap()).unwrap();
        assert!(url.as_str().starts_with("https://github.com/LaughingParrot/fortinet-auto-wifi-login/issues/new?"));
        let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).unwrap().1.into_owned();
        std::fs::remove_file(&link).unwrap();
        (get("title"), get("body"))
    };

    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let _timer = connect(&ui, store.clone());
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(940.0, 2000.0));
    // The settings are damaged or not: the first question comes first.
    assert_eq!(ui.get_tab(), Tab::Welcome);
    assert_eq!(ui.get_check_website(), "connectivitycheck.gstatic.com");
    press(&ui, "Yes, continue");
    assert_eq!(ui.get_tab(), Tab::Status);

    // The report leaves out who and where, can be edited, and is sent once.
    wait(&ui, "the notice", |ui| ui.get_reports().row_count() == 1);
    press(&ui, "Read report");
    assert_eq!(ui.get_tab(), Tab::Report);
    let text = ui.get_report_text();
    for secret in ["fw.private", "f2023xyz", "Hostel"] {
        assert!(!text.contains(secret) && !ui.get_report_title().contains(secret), "{secret} in {text}");
    }
    assert!(!link.exists(), "opened before the user pressed anything");
    ui.set_report_text(format!("{text}\nI had just woken my laptop.").into());
    press(&ui, "Send on GitHub");
    let (title, body) = opened();
    assert!(title.starts_with("Crash: ") && body.ends_with("woken my laptop."), "{title} {body}");
    assert!(ui.get_saved().contains("Submit it there"));
    assert!(report::pending(&store.dir).is_empty() && ui.get_reports().row_count() == 0);

    // Not sending is final, and leaves the crash file alone.
    crash::save(&store.dir, crashed("other"));
    press(&ui, "Status");
    press(&ui, "Read report");
    press(&ui, "Don't send");
    assert!(!link.exists() && report::pending(&store.dir).is_empty());
    assert_eq!((ui.get_tab(), crash::all(&store.dir).len()), (Tab::Status, 2));

    // Turned off, nothing is asked.
    crash::save(&store.dir, crashed("third"));
    wait(&ui, "the third", |ui| ui.get_reports().row_count() == 1);
    press(&ui, "Settings");
    let mut form = ui.get_settings();
    form.reports = false;
    ui.set_settings(form);
    press(&ui, "Save");
    wait(&ui, "silence", |ui| ui.get_reports().row_count() == 0);
    ui.invoke_open_report(0);
    ui.invoke_open_report(-1);
    assert_eq!(ui.get_tab(), Tab::Settings);

    // Feedback.
    press(&ui, "Help");
    ui.invoke_send_feedback(); // without a title it's still only a page to fill in
    let _ = opened();
    ui.set_feedback_kind(Kind::Contribute);
    ui.set_feedback_title("Hindi & more?".into());
    ui.set_feedback_text("I can translate.".into());
    press(&ui, "Continue on GitHub");
    let (title, body) = opened();
    assert!(
        title == "Contribution: Hindi & more?"
            && body.starts_with("I can translate.")
            && body.contains("System: Windows"),
        "{title} {body}"
    );
    ui.set_feedback_details(false);
    ui.set_feedback_text("é".repeat(9000).into());
    press(&ui, "Continue on GitHub");
    assert!(opened().1.contains("clipboard") && ui.get_saved().contains("too long"));

    // The look changes at once and is remembered.
    press(&ui, "Settings");
    for (look, choice, dark) in [(Look::Dark, Choice::Dark, true), (Look::Light, Choice::Light, false)] {
        ui.invoke_set_look(look);
        assert_eq!((store.config().unwrap().theme, ui.global::<Theme>().get_dark()), (choice, dark));
    }
    ui.invoke_set_system_colors(false);
    assert!(!store.config().unwrap().system_colors);
    assert_eq!(store.config().unwrap().profiles.len(), 1);

    // The side bar's status changes on every page.
    press(&ui, "Activity");
    store.set_paused(true).unwrap();
    wait(&ui, "the pause on another page", |ui| ui.get_status().paused);
    store.set_paused(false).unwrap();
    wait(&ui, "the end of the pause", |ui| !ui.get_status().paused);

    // Damaged settings show up in the health list.
    std::fs::write(store.config_path(), "oops = [").unwrap();
    wait(&ui, "the damage", |ui| ui.get_health().iter().any(|h| h.name == "Settings" && h.mark == Mark::Failed));
    ui.invoke_copy_log();

    // Saying no at the start leaves nothing running.
    ui.invoke_quit();
}
