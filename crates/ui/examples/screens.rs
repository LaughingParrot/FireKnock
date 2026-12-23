//! Draws every screen to PNG files without opening a window:
//! `cargo run -p fireknock --example screens -- <folder>`
use fireknock::*;
use fireknock_core::config::{Config, Profile};
use fireknock_core::store::State;
use fireknock_core::vpn::{Memory, Permission};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, ModelRc, PhysicalSize, Rgb8Pixel, VecModel};
use std::rc::Rc;

struct Headless(Rc<MinimalSoftwareWindow>);
impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> std::time::Duration {
        // Moves on with each call, so that every animation has ended.
        static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::time::Duration::from_millis(700 + 100 * CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

fn main() {
    let folder = std::path::PathBuf::from(std::env::args().nth(1).expect("give a folder"));
    std::fs::create_dir_all(&folder).unwrap();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    let dark = std::env::args().nth(2).is_some_and(|a| a == "dark");
    let seed = std::env::args()
        .nth(3)
        .and_then(|t| u32::from_str_radix(&t, 16).ok())
        .map_or(palette::OWN, |c| slint::Color::from_argb_encoded(0xff00_0000 | c));
    let (t, c) = (ui.global::<Theme>(), palette::derive(seed, dark));
    t.set_choice(if dark { slint::language::ColorScheme::Dark } else { slint::language::ColorScheme::Light });
    put_colors(&t, &c);
    ui.set_check_website("connectivitycheck.gstatic.com".into());
    ui.set_tab(Tab::Welcome);
    let save = |name: &str, width: u32, height: u32, scale: f32| {
        let (w, h) = ((width as f32 * scale) as u32, (height as f32 * scale) as u32);
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        window.set_size(PhysicalSize::new(w, h));
        for _ in 0..8 {
            slint::platform::update_timers_and_animations();
            window.draw_if_needed(|_| ());
        }
        window.request_redraw();
        let mut pixels = vec![Rgb8Pixel::default(); (w * h) as usize];
        window.draw_if_needed(|r| {
            r.render(&mut pixels, w as usize);
        });
        let mut png = png::Encoder::new(std::fs::File::create(folder.join(format!("{name}.png"))).unwrap(), w, h);
        png.set_color(png::ColorType::Rgb);
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        png.write_header().unwrap().write_image_data(&bytes).unwrap();
    };

    let mut p = Profile::new("BITS Pilani", "https://fw.bits-pilani.ac.in:8090", "student01");
    p.session_minutes = 240;
    let config = Config {
        profiles: vec![p, Profile::new("Hostel gateway", "https://192.168.1.1:1003", "student01")],
        ..Config::default()
    };
    let view = |status: &str, running, paused| {
        let s = State {
            status: status.into(),
            profile: Some("BITS Pilani".into()),
            logged_in_at: Some(0),
            expires_at: Some(14_400),
            detail: "no Fortinet login form (status 200)".into(),
            ..State::default()
        };
        forms::status(&config, Some(&s), &Memory::default(), running, paused, 4_320)
    };
    let list: Vec<_> = config
        .profiles
        .iter()
        .enumerate()
        .map(|(i, p)| Network { name: p.name.as_str().into(), portal: p.portal.as_str().into(), enabled: i == 0 })
        .collect();
    ui.set_networks(ModelRc::new(VecModel::from(list)));

    save("welcome", 940, 700, 1.0);
    ui.set_tab(Tab::Erase);
    save("erase", 940, 640, 1.0);
    ui.set_erased(true);
    save("erased", 940, 640, 1.0);
    ui.set_erased(false);
    ui.set_tab(Tab::Status);
    ui.set_status(view("online", true, false));
    save("status", 940, 640, 1.25);
    save("status-small", 640, 480, 1.0);
    ui.set_status(view("rejected", true, false));
    save("rejected", 940, 640, 1.0);
    ui.set_status(view("problem", true, false));
    save("problem", 940, 640, 1.0);
    ui.set_status(view("online", false, false));
    save("off", 940, 640, 1.0);
    let mut memory = Memory::default();
    let portal = &config.profiles[0].portal;
    memory.addresses.insert(portal.clone(), [172, 24, 3, 254].into());
    memory.set("CloudflareWARP", portal, Permission::Waiting, 0);
    let s = State {
        status: "online".into(),
        profile: Some("BITS Pilani".into()),
        logged_in_at: Some(0),
        expires_at: Some(14_400),
        vpn: Some("CloudflareWARP".into()),
        direct: Some(false),
        ..State::default()
    };
    ui.set_status(forms::status(&config, Some(&s), &memory, true, false, 4_320));
    save("vpn-blocked", 940, 760, 1.0);
    memory.set("CloudflareWARP", portal, Permission::Allowed, 0);
    memory.set("Mullvad", portal, Permission::Unsupported, 0);
    ui.set_status(forms::status(&config, Some(&State { direct: Some(true), ..s }), &memory, true, false, 4_320));
    save("vpn-works", 940, 640, 1.0);
    ui.set_vpns(ModelRc::new(VecModel::from(forms::vpns(&config, &memory))));
    let crash = fireknock_core::crash::Crash {
        kind: "panic".into(),
        time: 1_798_023_423,
        version: "0.1.0".into(),
        system: "Windows 11 (build 26300), x86_64".into(),
        program: "watcher".into(),
        thread: "main".into(),
        message: "index out of bounds: the len is 0 but the index is 7".into(),
        place: "crates/core/src/portal.rs:120:14".into(),
        trace: "   0: fireknock_core::portal::find_link\n   1: fireknock_watcher::watch::run".into(),
        log: "2026-12-23T10:57:03Z INFO watcher/login logged in to BITS Pilani".into(),
        ..Default::default()
    };
    ui.set_reports(ModelRc::new(VecModel::from(forms::reports(std::slice::from_ref(&crash), 1_798_030_000))));
    ui.set_tab(Tab::Help);
    save("help", 940, 1150, 1.0);
    ui.set_tab(Tab::Report);
    let (title, text) = fireknock_core::report::draft(&crash, &config);
    ui.set_report_headline(fireknock_core::report::headline(&crash).into());
    ui.set_report_title(title.into());
    ui.set_report_text(text.into());
    save("report", 940, 760, 1.0);
    ui.set_tab(Tab::Status);
    save("status-report", 940, 640, 1.0);
    ui.set_tab(Tab::Networks);
    save("networks", 940, 640, 1.0);
    ui.set_tab(Tab::Settings);
    ui.set_settings(forms::settings(&config));
    save("settings", 940, 640, 1.0);
    ui.set_advanced(true);
    save("settings-advanced", 940, 1250, 1.0);
    ui.set_tab(Tab::Edit);
    ui.set_network(forms::network(&config.profiles[0]));
    save("edit", 940, 1500, 1.0);
    ui.set_tab(Tab::Activity);
    {
        use fireknock_core::health::{Check, Health};
        use fireknock_core::log::{Entry, Level, Part};
        let check = |health, detail: &str, since| Check { health, detail: detail.into(), since };
        let checks = [
            (Part::App, check(Health::Good, "Running", 0)),
            (Part::Internet, check(Health::Good, "Working", 3000)),
            (Part::Portal, check(Health::Good, "BITS Pilani answers", 3000)),
            (Part::Login, check(Health::Good, "The last login worked", 3000)),
            (Part::Vpn, check(Health::Attention, "CloudflareWARP appears to be blocking BITS Pilani", 4000)),
            (Part::Notifications, check(Health::Idle, "Turned off in the settings", 0)),
        ]
        .into();
        ui.set_health(ModelRc::new(VecModel::from(forms::health(&checks, true, None, 4320))));
        let entry =
            |time, level, part, text: &str| Entry { time, level, program: "watcher".into(), part, text: text.into() };
        ui.set_log(ModelRc::new(VecModel::from(forms::log(
            vec![
                entry(4000, Level::Warn, Part::Vpn, "CloudflareWARP appears to be blocking BITS Pilani"),
                entry(3000, Level::Info, Part::Login, "logged in to BITS Pilani"),
                entry(0, Level::Info, Part::App, "started version 0.1.0"),
            ],
            false,
            4320,
        ))));
        ui.set_log_folder("C:\\Users\\you\\AppData\\Local\\fireknock-data".into());
    }
    save("activity", 940, 1150, 1.0);
    ui.set_tab(Tab::Setup);
    save("setup-find", 940, 640, 1.0);
    ui.set_step(Step::Busy);
    ui.set_busy_text("Looking for a portal".into());
    save("setup-busy", 940, 640, 1.0);
    ui.set_step(Step::Confirm);
    ui.set_found(Found {
        address: "fw.bits-pilani.ac.in:8090".into(),
        name: "BITS Pilani".into(),
        certificate: "Trusted by your system".into(),
        ..Default::default()
    });
    save("setup-confirm", 940, 640, 1.0);
    ui.set_found(Found { address: "192.168.1.1:1003".into(), name: "192.168.1.1".into(), certificate: "Not trusted by your system".into(), fingerprint: "ab12".repeat(16).into(), warning: "Many Fortinet portals use their own certificate. Approve it only on the real network: if someone is imitating the portal, they could read your password.".into(), ..Default::default() });
    save("setup-certificate", 940, 640, 1.0);
    ui.set_step(Step::SignIn);
    ui.set_username("student01".into());
    ui.set_password("sample-only".into());
    save("setup-sign-in", 940, 640, 1.0);
    ui.set_step(Step::Done);
    ui.set_done_title("Login works".into());
    ui.set_done_text("You are online through BITS Pilani.".into());
    ui.set_autostart(true);
    save("setup-done", 940, 640, 1.0);

    // The same screens on a phone.
    let phone = |name: &str| save(name, 393, 800, 1.0);
    ui.set_phone(true);
    phone("phone-done");
    ui.set_step(Step::Find);
    phone("phone-find");
    ui.set_step(Step::SignIn);
    phone("phone-sign-in");
    ui.set_tab(Tab::Status);
    ui.set_status(view("online", true, false));
    let reports = ui.get_reports();
    ui.set_reports(ModelRc::default());
    phone("phone-status");
    ui.set_reports(reports);
    ui.set_status(view("rejected", true, false));
    phone("phone-rejected");
    let mut v = forms::status(
        &config,
        Some(&State {
            status: "online".into(),
            vpn: Some("Unknown VPN".into()),
            direct: Some(false),
            ..State::default()
        }),
        &Memory::default(),
        true,
        false,
        0,
    );
    (v.vpn_portal, v.vpn_waiting, v.tone) = ("x".into(), true, Tone::Clay);
    (v.problem, v.problem_text) = ("Your VPN blocks automatic login".into(), "In your VPN's settings, leave FireKnock out of the VPN. This is often called split tunnelling or excluded apps.".into());
    ui.set_status(v);
    phone("phone-vpn");
    ui.set_tab(Tab::Networks);
    phone("phone-networks");
    ui.set_tab(Tab::Settings);
    ui.set_advanced(false);
    phone("phone-settings");
    ui.set_tab(Tab::Help);
    phone("phone-help");
    ui.set_tab(Tab::Activity);
    phone("phone-activity");
    ui.set_tab(Tab::Report);
    phone("phone-report");
    ui.set_tab(Tab::Welcome);
    phone("phone-welcome");
    ui.set_tab(Tab::Edit);
    save("phone-edit", 393, 1100, 1.0);

    // The installer, last, because it takes over the only window.
    let ui = InstallerWindow::new().unwrap();
    ui.show().unwrap();
    put_colors(&ui.global::<Theme>(), &c);
    ui.set_version("0.1.0".into());
    for (removing, name) in [(false, "install"), (true, "uninstall")] {
        ui.set_removing(removing);
        for (step, part) in [(InstallStep::Ask, "ask"), (InstallStep::Working, "working"), (InstallStep::Done, "done")]
        {
            ui.set_step(step);
            save(&format!("{name}-{part}"), 440, 460, 1.0);
        }
    }
    ui.set_problem("fireknock.exe: Access is denied. (os error 5)".into());
    ui.set_step(InstallStep::Failed);
    save("uninstall-failed", 440, 460, 1.0);
}
