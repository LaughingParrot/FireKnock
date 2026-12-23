// No console window behind the app on Windows.
#![windows_subsystem = "windows"]

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        #[cfg(windows)]
        Some("--install" | "--uninstall") => fireknock::installer::run(&args),
        Some("--background") => fireknock::start_in_background(),
        _ => fireknock::run(),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
