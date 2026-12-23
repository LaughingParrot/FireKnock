// No console window behind the app on Windows.
#![windows_subsystem = "windows"]

fn main() -> std::process::ExitCode {
    let result =
        if std::env::args().any(|a| a == "--background") { fireknock::start_in_background() } else { fireknock::run() };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
