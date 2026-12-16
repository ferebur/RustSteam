#![windows_subsystem = "windows"]

mod ui;

fn main() {
    if let Err(e) = ui::run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
