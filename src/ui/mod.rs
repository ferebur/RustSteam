//! UI layer: Slint-generated bindings and application wiring.
//!
//! The game list is scanned in a background thread so the UI thread stays
//! responsive; the result is delivered back through
//! [`slint::invoke_from_event_loop`]. Search filtering and display formatting
//! are thin presentation logic here; all Steam-specific logic lives in the
//! `ruststeam` library crate.

use std::sync::{Arc, Mutex};

use ruststeam::steam::discovery::{discover_library_folders, DiscoveryError};
use ruststeam::steam::launch::launch;
use ruststeam::steam::manifest::{scan_installed_games, InstalledGame};

slint::include_modules!();

/// Bytes in one megabyte.
const BYTES_PER_MB: u64 = 1_048_576;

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

    // Clicking a game row launches it through the steam:// protocol. The
    // outcome is fire-and-forget; a failure is shown as a status hint.
    {
        let app_weak = app.as_weak();
        app.on_game_clicked(move |app_id| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            // Steam app ids are positive u32 values; the UI carries an i32.
            let outcome = u32::try_from(app_id)
                .map_err(|_| "Некорректный идентификатор игры.".to_string())
                .and_then(|id| launch(id).map_err(|err| err.to_string()));
            if let Err(message) = outcome {
                app.set_status_hint(message.into());
            }
        });
    }

    // The full, unfiltered game list, shared between the search callback and
    // the scan-result handler. A Mutex (instead of a RefCell) because the
    // scan thread hands its result over through the event loop.
    let all_games: Arc<Mutex<Vec<GameEntry>>> = Arc::new(Mutex::new(Vec::new()));

    // Search re-filters the list by game name or app id.
    {
        let app_weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        app.on_search_changed(move |text| {
            if let Some(app) = app_weak.upgrade() {
                show_filtered_games(&app, &all_games, &text);
            }
        });
    }

    // Library scan in a background thread; the result is applied on the UI
    // thread through the event loop.
    {
        let app_weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        std::thread::spawn(move || {
            let scanned =
                discover_library_folders().map(|libraries| scan_installed_games(&libraries));
            // Deliver the result to the UI thread. An error here means the
            // event loop is already gone, i.e. the app is shutting down.
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                match scanned {
                    Ok(games) => {
                        *lock_games(&all_games) = games.iter().map(to_game_entry).collect();
                        app.set_library_hint(if games.is_empty() {
                            "В библиотеках нет установленных игр.".into()
                        } else {
                            "".into()
                        });
                        show_filtered_games(&app, &all_games, &app.get_search_text());
                    }
                    Err(DiscoveryError::SteamNotFound) => {
                        app.set_library_hint("Steam не найден на этом компьютере.".into());
                    }
                    Err(err) => {
                        app.set_library_hint(format!("Не удалось найти игры: {err}").into());
                    }
                }
            });
        });
    }

    app.run()
}

/// Locks the shared game list, recovering from poisoning: the list is only
/// ever replaced as a whole on the UI thread, so a panic elsewhere cannot
/// leave it inconsistent.
fn lock_games(all_games: &Mutex<Vec<GameEntry>>) -> std::sync::MutexGuard<'_, Vec<GameEntry>> {
    all_games.lock().unwrap_or_else(|err| err.into_inner())
}

/// Filters the full list by `query` and pushes the result into the UI model.
fn show_filtered_games(app: &AppWindow, all_games: &Mutex<Vec<GameEntry>>, query: &str) {
    let query = query.trim().to_lowercase();
    let visible: Vec<GameEntry> = lock_games(all_games)
        .iter()
        .filter(|game| matches_query(game, &query))
        .cloned()
        .collect();
    app.set_game_entries(slint::ModelRc::new(slint::VecModel::from(visible)));
}

/// Whether `game` matches the trimmed, lowercased `query`: an empty query
/// matches everything, otherwise the query must occur in the game name or in
/// the app id.
fn matches_query(game: &GameEntry, query: &str) -> bool {
    query.is_empty()
        || game.name.to_lowercase().contains(query)
        || game.app_id.to_string().contains(query)
}

/// Maps an installed game to its display representation.
fn to_game_entry(game: &InstalledGame) -> GameEntry {
    GameEntry {
        name: game.name.clone().into(),
        app_id: game.app_id as i32,
        size_text: format_size(game.size_on_disk).into(),
        library: game.library.display().to_string().into(),
    }
}

/// Formats a byte count as a short human-readable string, e.g. `45.2 GB`.
fn format_size(bytes: u64) -> String {
    const GB: u64 = 1_024 * BYTES_PER_MB;
    if bytes >= GB {
        // `as f64` is fine here: the value only feeds a display string and
        // the tiny rounding error is invisible at one decimal place.
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= BYTES_PER_MB {
        format!("{} MB", bytes / BYTES_PER_MB)
    } else {
        format!("{} KB", bytes / 1_024)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_size, matches_query, GameEntry, BYTES_PER_MB};

    #[test]
    fn formats_sizes() {
        assert_eq!(format_size(0), "0 KB");
        assert_eq!(format_size(2_048), "2 KB");
        assert_eq!(format_size(BYTES_PER_MB), "1 MB");
        assert_eq!(format_size(512 * BYTES_PER_MB), "512 MB");
        assert_eq!(format_size(1_073_741_824), "1.0 GB");
        assert_eq!(format_size(48_573_243_456), "45.2 GB");
    }

    #[test]
    fn matches_by_name_or_app_id() {
        let game = GameEntry {
            name: "Team Fortress 2".into(),
            app_id: 440,
            size_text: "45.2 GB".into(),
            library: r"C:\Steam".into(),
        };
        assert!(matches_query(&game, ""));
        assert!(matches_query(&game, "team"));
        assert!(matches_query(&game, "440"));
        assert!(!matches_query(&game, "dota"));
    }
}
