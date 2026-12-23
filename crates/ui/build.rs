fn main() {
    // Tests find buttons through debug information. Released programs leave it out.
    let debug = std::env::var("PROFILE").is_ok_and(|p| p == "debug");
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into()).with_debug_info(debug);
    slint_build::compile_with_config("ui/app.slint", config).expect("the window design has a mistake");

    // The icon Windows shows for the program file.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("icons/icon.ico").set("ProductName", "Fortinet Auto Login").set("FileDescription", "Fortinet Auto Login");
        r.compile().expect("couldn't add the icon");
    }
}
