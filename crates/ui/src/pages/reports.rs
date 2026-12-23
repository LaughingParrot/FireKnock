//! The log, crash reports and feedback. Nothing is sent from here: GitHub opens in the
//! browser with the text filled in.
use super::{open_tab, refresh, show_result};
use crate::{AppWindow, Kind, Tab, watcher};
use fireknock_core::config::Config;
use fireknock_core::crash::{self, Crash};
use fireknock_core::log::{self, Level, Part};
use fireknock_core::report::{self, Decision, Feedback};
use fireknock_core::store::Store;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

/// Connects this page's buttons.
pub fn connect(window: &AppWindow, data: &Store) {
    // The crash or problem whose report is open.
    let reading: Rc<RefCell<Option<Crash>>> = Rc::default();
    on!(window, data, on_only_problems_changed, |ui, store| refresh(&ui, &store));
    on!(window, data, on_copy_log, |ui, store| {
        let lines: Vec<_> = log::recent(&store.dir, 1000)
            .iter()
            .rev()
            .map(|e| format!("{} {} {}/{} {}", log::stamp(e.time), e.level.name(), e.program, e.part.name(), e.text))
            .collect();
        // The log is copied to give it to someone else.
        let text = format!("FireKnock {} on {}\n{}", env!("CARGO_PKG_VERSION"), crash::system(), lines.join("\n"));
        ui.invoke_copy_text(report::clean(&text, &store.config().unwrap_or_default()).into());
        ui.set_saved("Copied, without names and addresses".into());
    });
    {
        let reading = reading.clone();
        on!(window, data, on_open_report, |ui, store, index| {
            let settings = store.config();
            let Some(c) = waiting(&store, &settings).into_iter().nth(index as usize) else { return };
            let (title, text) = report::draft(&c, &settings.unwrap_or_default());
            open_tab(&ui, &store, Tab::Report);
            ui.set_report_headline(report::headline(&c).into());
            ui.set_report_title(title.into());
            ui.set_report_text(text.into());
            reading.replace(Some(c));
        });
    }
    {
        let reading = reading.clone();
        on!(window, data, on_send_report, |ui, store| {
            let result = open_issue(&ui, &ui.get_report_title(), &ui.get_report_text());
            // It stays open, so the text can still be copied.
            let result = result.and_then(|()| {
                reading.borrow().as_ref().map_or(Ok(()), |c| report::decide(&store.dir, c, Decision::Opened))
            });
            show_result(&ui, result, |()| refresh(&ui, &store));
        });
    }
    on!(window, data, on_decline_report, |ui, store| {
        let result = reading.take().map_or(Ok(()), |c| report::decide(&store.dir, &c, Decision::Declined));
        open_tab(&ui, &store, Tab::Status);
        show_result(&ui, result, |()| ());
    });
    on!(window, data, on_send_feedback, |ui, _store| {
        let kind = match ui.get_feedback_kind() {
            Kind::Idea => Feedback::Idea,
            Kind::Bug => Feedback::Bug,
            Kind::Contribute => Feedback::Contribute,
        };
        let (title, text) =
            report::feedback(kind, &ui.get_feedback_title(), &ui.get_feedback_text(), ui.get_feedback_details());
        show_result(&ui, open_issue(&ui, &title, &text), |()| ());
    });
}

/// Crashes and problems to ask about. None if the user turned that off.
pub fn waiting(store: &Store, settings: &Result<Config, String>) -> Vec<Crash> {
    type Read = (std::path::PathBuf, [Option<SystemTime>; 2], Instant, Vec<Crash>);
    thread_local!(static LAST: RefCell<Option<Read>> = const { RefCell::new(None) });
    if settings.as_ref().is_ok_and(|c| !c.problem_reports) {
        return vec![];
    }
    let changed = report::changed_at(&store.dir);
    LAST.with_borrow_mut(|last| {
        // Now and then anyway, in case a file was still being written.
        if let Some((dir, at, read, list)) = last
            && *dir == store.dir
            && *at == changed
            && read.elapsed() < Duration::from_secs(15)
        {
            return list.clone();
        }
        let list = report::pending(&store.dir);
        *last = Some((store.dir.clone(), changed, Instant::now(), list.clone()));
        list
    })
}

/// Opens GitHub with an issue filled in.
fn open_issue(ui: &AppWindow, title: &str, text: &str) -> Result<(), String> {
    let (link, cut) = report::issue_link(title, text);
    if cut {
        ui.invoke_copy_text(text.into());
    }
    watcher::open_link(&link)
        .map_err(|e| format!("Couldn't open your browser: {e}. You can copy the text and send it another way."))?;
    log::note(Level::Info, Part::Window, "opened GitHub with a filled-in issue");
    ui.set_saved(
        if cut {
            "GitHub opened. The text was too long for the link, so paste it there from your clipboard."
        } else {
            "GitHub opened in your browser. Submit it there to send it."
        }
        .into(),
    );
    Ok(())
}
