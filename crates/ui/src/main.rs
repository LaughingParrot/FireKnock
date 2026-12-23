// No console window behind the app on Windows.
#![windows_subsystem = "windows"]

fn main() -> std::process::ExitCode {
    let result = if std::env::args().any(|a| a == "--background") {
        fortinet_ui::start_in_background()
    } else {
        fortinet_ui::run()
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
