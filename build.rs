fn main() {
    // Compile the UI with the dark Fluent style (applied at compile time).
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();

    // Embed the application icon into the exe so it shows up in Explorer,
    // on the taskbar and in shortcuts.
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/ruststeam.ico");
        res.compile().unwrap();
    }
}
