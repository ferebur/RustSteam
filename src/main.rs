#![windows_subsystem = "windows"]

mod chat;
mod ui;

fn main() {
    if let Err(e) = ui::run() {
        // The windows subsystem hides stderr, so the file log is the only
        // trace of a startup failure.
        ruststeam::log::log_error(&format!("Не удалось запустить интерфейс: {e}"));
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
