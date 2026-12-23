//! The window's colours: light, dark or the system's.
use crate::{AppWindow, Look, Theme, palette};
use fireknock_core::config::Theme as Choice;
use slint::ComponentHandle;

#[cfg(not(target_os = "android"))]
thread_local!(static TITLE_BAR: std::cell::Cell<Option<Choice>> = const { std::cell::Cell::new(None) });

/// A new window starts with the system's title bar.
pub fn start(ui: &AppWindow, choice: Choice) {
    #[cfg(not(target_os = "android"))]
    TITLE_BAR.set(None);
    ui.set_look(match choice {
        Choice::System => Look::System,
        Choice::Light => Look::Light,
        Choice::Dark => Look::Dark,
    });
    paint(ui);
}

pub fn choice(look: Look) -> Choice {
    match look {
        Look::System => Choice::System,
        Look::Light => Choice::Light,
        Look::Dark => Choice::Dark,
    }
}

pub fn put_colors(theme: &Theme, c: &palette::Colors) {
    theme.set_bg(c.bg);
    theme.set_raised(c.raised);
    theme.set_line(c.line);
    theme.set_edge(c.edge);
    theme.set_text(c.text);
    theme.set_soft(c.soft);
    theme.set_accent(c.accent);
}

/// Colours the window as chosen. The title bar and Android's own bars don't
/// follow by themselves.
pub fn paint(ui: &AppWindow) {
    use slint::language::ColorScheme;
    let choice = choice(ui.get_look());
    #[allow(unused_mut)]
    let mut scheme = match choice {
        Choice::System => ColorScheme::Unknown,
        Choice::Light => ColorScheme::Light,
        Choice::Dark => ColorScheme::Dark,
    };
    #[cfg(not(target_os = "android"))]
    {
        use slint::winit_030::{WinitWindowAccessor, winit::window::Theme as Bar};
        let bar = match choice {
            Choice::System => None,
            Choice::Light => Some(Bar::Light),
            Choice::Dark => Some(Bar::Dark),
        };
        let now = ui.window().with_winit_window(|w| {
            if TITLE_BAR.replace(Some(choice)) != Some(choice) {
                w.set_theme(bar);
            }
            w.theme()
        });
        // Slint can still remember an earlier choice as the system's.
        if choice == Choice::System {
            scheme = match now.flatten() {
                Some(Bar::Dark) => ColorScheme::Dark,
                Some(Bar::Light) => ColorScheme::Light,
                None => ColorScheme::Unknown,
            };
        }
    }
    let theme = ui.global::<Theme>();
    if theme.get_choice() != scheme {
        theme.set_choice(scheme);
    }
    let seed = if ui.get_system_colors() { theme.get_seed() } else { palette::OWN };
    let c = palette::derive(seed, theme.get_dark());
    if theme.get_bg() != c.bg || theme.get_accent() != c.accent {
        put_colors(&theme, &c);
    }
    #[cfg(target_os = "android")]
    crate::watcher::color_bars(theme.get_dark());
}
