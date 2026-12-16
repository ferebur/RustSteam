//! UI layer: Slint-generated bindings and application wiring.

slint::include_modules!();

/// Builds the application, wires UI logic and runs the event loop.
pub fn run() -> Result<(), slint::PlatformError> {
    let app = AppWindow::new()?;

    // Sidebar section switching.
    {
        let app_weak = app.as_weak();
        app.on_nav_clicked(move |section| {
            if let Some(app) = app_weak.upgrade() {
                app.set_active_section(section);
            }
        });
    }

    app.run()
}
