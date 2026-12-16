fn main() {
    // Compile the UI with the dark Fluent style (applied at compile time).
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
}
