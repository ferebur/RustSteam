//! UI layer: Slint-generated bindings and application wiring.
//!
//! The game and downloads lists are scanned in background threads so the UI
//! thread stays responsive; the results are delivered back through
//! [`slint::invoke_from_event_loop`]. The Settings section stores an optional
//! Steam path override in a settings file, and every scan honours it. Search
//! filtering and display formatting are thin presentation logic here; all
//! Steam-specific logic lives in the `ruststeam` library crate.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ruststeam::settings::Settings;
use ruststeam::steam::discovery::{
    discover_libraries, discover_library_folders_with, resolve_steam_root, DiscoveryError,
};
use ruststeam::steam::downloads::{scan_active_downloads, ActiveDownload};
use ruststeam::steam::launch::launch;
use ruststeam::steam::manifest::{scan_installed_games, InstalledGame};
use ruststeam::steam::processes::{is_game_running, running_process_image_paths};

slint::include_modules!();

/// Bytes in one megabyte.
const BYTES_PER_MB: u64 = 1_048_576;

/// Builds the application, wires UI logic and runs the event loop.
pub fn run() -> Result<(), slint::PlatformError> {
    let app = AppWindow::new()?;
    // Weak handle shared by every callback and background thread, so none of
    // them keeps the window alive on its own.
    let app_weak = app.as_weak();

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

    // Settings file: loaded once at startup, persisted on every change. A
    // load failure is not fatal — the app falls back to automatic detection
    // and says so in the hint.
    let settings_path = settings_file_path();
    let (settings, load_error) = match Settings::load(&settings_path) {
        Ok(settings) => (settings, None),
        Err(err) => (Settings::default(), Some(err)),
    };
    if let Some(err) = load_error {
        app.set_settings_hint(
            format!("Не удалось прочитать настройки: {err}. Действует автопоиск Steam.").into(),
        );
    }
    // Current Steam path override, shared between the callbacks and the scan
    // threads (each thread gets a snapshot).
    app.set_steam_path_text(
        settings
            .steam_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
            .into(),
    );
    let steam_override: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(settings.steam_path));

    // The full, unfiltered game list with the status badges baked in, shared
    // between the search callback and the scan-result handler. A Mutex
    // (instead of a RefCell) because the scan thread hands its result over
    // through the event loop.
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

    // The downloads toolbar button rescans the active downloads.
    {
        let app_weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        let steam_override = Arc::clone(&steam_override);
        app.on_downloads_refresh_requested(move || {
            if let Some(app) = app_weak.upgrade() {
                refresh_downloads(&app, &all_games, &steam_override);
            }
        });
    }

    // Settings: applying an override validates it, persists it and rescans
    // the libraries (and then the downloads) so the new Steam root takes
    // effect immediately.
    {
        let app_weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        let steam_override = Arc::clone(&steam_override);
        let settings_path = settings_path.clone();
        app.on_steam_apply_requested(move |path_text| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let text = path_text.trim().to_string();
            if text.is_empty() {
                app.set_settings_hint("Введите путь к Steam или нажмите «Сбросить».".into());
                return;
            }
            let path = PathBuf::from(&text);
            if !Settings::looks_like_steam_root(&path) {
                app.set_settings_hint(
                    format!("Каталог {text} не похож на Steam: нет подпапки steamapps.").into(),
                );
                return;
            }
            if let Err(err) = (Settings {
                steam_path: Some(path.clone()),
            })
            .save(&settings_path)
            {
                app.set_settings_hint(format!("Не удалось сохранить настройки: {err}.").into());
                return;
            }
            *lock_override(&steam_override) = Some(path);
            app.set_settings_hint("Настройки сохранены. Пересканирование библиотек…".into());
            refresh_library(&app_weak, &all_games, &steam_override);
        });
    }

    // Settings: resetting clears the override and returns to automatic
    // detection.
    {
        let app_weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        let steam_override = Arc::clone(&steam_override);
        let settings_path = settings_path.clone();
        app.on_steam_reset_requested(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            match Settings::default().save(&settings_path) {
                Ok(()) => {
                    *lock_override(&steam_override) = None;
                    app.set_steam_path_text("".into());
                    app.set_settings_hint(
                        "Переопределение сброшено. Ищем Steam автоматически…".into(),
                    );
                    refresh_library(&app_weak, &all_games, &steam_override);
                }
                Err(err) => {
                    app.set_settings_hint(format!("Не удалось сохранить настройки: {err}.").into());
                }
            }
        });
    }

    // Initial scan of the libraries; its result also starts the first
    // downloads scan.
    refresh_library(&app_weak, &all_games, &steam_override);

    app.run()
}

/// Locks the shared game list, recovering from poisoning: the list is only
/// ever replaced as a whole on the UI thread, so a panic elsewhere cannot
/// leave it inconsistent.
fn lock_games(all_games: &Mutex<Vec<GameEntry>>) -> std::sync::MutexGuard<'_, Vec<GameEntry>> {
    all_games.lock().unwrap_or_else(|err| err.into_inner())
}

/// Locks the shared Steam path override, recovering from poisoning like
/// [`lock_games`].
fn lock_override(
    steam_override: &Mutex<Option<PathBuf>>,
) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
    steam_override.lock().unwrap_or_else(|err| err.into_inner())
}

/// Path of the settings file: `%APPDATA%\RustSteam\settings.ini`, with a
/// fallback to the temp directory when `APPDATA` is not set so the app keeps
/// working (without persistence) in exotic environments.
fn settings_file_path() -> PathBuf {
    match std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
        Some(appdata) => PathBuf::from(appdata)
            .join("RustSteam")
            .join("settings.ini"),
        None => std::env::temp_dir().join("RustSteam").join("settings.ini"),
    }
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

/// Maps an installed game to its display representation. The status is
/// computed from the manifest fields and the running-process snapshot:
/// updating takes precedence over running, which takes precedence over
/// installed.
fn to_game_entry(game: &InstalledGame, running: &[PathBuf]) -> GameEntry {
    GameEntry {
        name: game.name.clone().into(),
        app_id: game.app_id as i32,
        size_text: format_size(game.size_on_disk).into(),
        library: game.library.display().to_string().into(),
        status: game_status(game, running),
    }
}

/// Status badge of a scanned game: updating while bytes are left to
/// download, running while its executable is among `running`, installed
/// otherwise.
fn game_status(game: &InstalledGame, running: &[PathBuf]) -> GameStatus {
    if game.bytes_to_download > 0 {
        GameStatus::Updating
    } else if is_game_running(&game.library, &game.install_dir, running) {
        GameStatus::Running
    } else {
        GameStatus::Installed
    }
}

/// Scans all libraries for the installed games in a background thread,
/// honouring the Steam path override, and pushes the result into the UI
/// model. The resolved Steam root is shown in the Settings section; after a
/// successful scan the downloads are refreshed too, since the game names
/// come from this list.
fn refresh_library(
    app: &slint::Weak<AppWindow>,
    all_games: &Arc<Mutex<Vec<GameEntry>>>,
    steam_override: &Arc<Mutex<Option<PathBuf>>>,
) {
    let app = app.clone();
    let all_games = Arc::clone(all_games);
    let steam_override = Arc::clone(steam_override);
    // Snapshot the override; the scan thread never touches the shared state.
    let override_root = lock_override(&steam_override).clone();
    std::thread::spawn(move || {
        let scanned = resolve_steam_root(override_root.as_deref())
            .and_then(|root| discover_libraries(&root).map(|libraries| (root, libraries)))
            .map(|(root, libraries)| {
                let games = scan_installed_games(&libraries);
                // One process snapshot for the whole list; taken after the
                // manifest scan so the status is as fresh as possible.
                let running = running_process_image_paths();
                (root, games, running)
            });
        // Deliver the result to the UI thread. An error here means the
        // event loop is already gone, i.e. the app is shutting down.
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app.upgrade() else {
                return;
            };
            match scanned {
                Ok((root, games, running)) => {
                    app.set_steam_root_text(root.display().to_string().into());
                    *lock_games(&all_games) = games
                        .iter()
                        .map(|game| to_game_entry(game, &running))
                        .collect();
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
            // Start the downloads scan; the installed games are already
            // known, so download rows can show real names.
            refresh_downloads(&app, &all_games, &steam_override);
        });
    });
}

/// Scans all libraries for active downloads in a background thread and
/// pushes the result into the UI model. Each download's name is resolved
/// against the installed-games list; a game that is not installed yet gets a
/// placeholder name built from its app id.
fn refresh_downloads(
    app: &AppWindow,
    all_games: &Arc<Mutex<Vec<GameEntry>>>,
    steam_override: &Arc<Mutex<Option<PathBuf>>>,
) {
    let app = app.as_weak();
    let all_games = Arc::clone(all_games);
    let steam_override = Arc::clone(steam_override);
    // Snapshot the override; the scan thread never touches the shared state.
    let override_root = lock_override(&steam_override).clone();
    std::thread::spawn(move || {
        let scanned = discover_library_folders_with(override_root.as_deref())
            .map(|libraries| scan_active_downloads(&libraries));
        // Deliver the result to the UI thread. An error here means the
        // event loop is already gone, i.e. the app is shutting down.
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app.upgrade() else {
                return;
            };
            match scanned {
                Ok(downloads) => {
                    let entries: Vec<GameEntry> = downloads
                        .iter()
                        .map(|download| {
                            let name = find_game_name(&all_games, download.app_id);
                            to_download_entry(download, name)
                        })
                        .collect();
                    app.set_download_entries(slint::ModelRc::new(slint::VecModel::from(entries)));
                    app.set_downloads_hint(if downloads.is_empty() {
                        "Активных загрузок нет.".into()
                    } else {
                        "".into()
                    });
                }
                Err(DiscoveryError::SteamNotFound) => {
                    app.set_downloads_hint("Steam не найден на этом компьютере.".into());
                }
                Err(err) => {
                    app.set_downloads_hint(format!("Не удалось проверить загрузки: {err}").into());
                }
            }
        });
    });
}

/// Maps an active download to its display representation. Downloads are
/// listed in their own section without status badges, so the status is set
/// to the neutral `Installed`.
fn to_download_entry(download: &ActiveDownload, name: String) -> GameEntry {
    GameEntry {
        name: name.into(),
        app_id: download.app_id as i32,
        size_text: format_size(download.downloaded_bytes).into(),
        library: download.library.display().to_string().into(),
        status: GameStatus::Installed,
    }
}

/// Display name of the game with `app_id`: the name from the installed-games
/// list when the game is installed, otherwise a placeholder built from the
/// app id (a downloading game need not be installed yet).
fn find_game_name(all_games: &Mutex<Vec<GameEntry>>, app_id: u32) -> String {
    lock_games(all_games)
        .iter()
        .find(|game| game.app_id == app_id as i32)
        .map(|game| game.name.as_str().to_string())
        .unwrap_or_else(|| format!("Игра {app_id}"))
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
    use super::{
        find_game_name, format_size, game_status, matches_query, to_download_entry, GameEntry,
        GameStatus, BYTES_PER_MB,
    };
    use ruststeam::steam::downloads::ActiveDownload;
    use ruststeam::steam::manifest::InstalledGame;
    use std::path::PathBuf;
    use std::sync::Mutex;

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
            status: GameStatus::Installed,
        };
        assert!(matches_query(&game, ""));
        assert!(matches_query(&game, "team"));
        assert!(matches_query(&game, "440"));
        assert!(!matches_query(&game, "dota"));
    }

    #[test]
    fn download_entry_shows_downloaded_bytes() {
        let download = ActiveDownload {
            app_id: 730,
            library: PathBuf::from(r"C:\Steam"),
            downloaded_bytes: 3 * BYTES_PER_MB / 2,
        };
        let entry = to_download_entry(&download, "Counter-Strike 2".to_string());
        assert_eq!(entry.name.as_str(), "Counter-Strike 2");
        assert_eq!(entry.app_id, 730);
        assert_eq!(entry.size_text.as_str(), "1 MB");
        assert_eq!(entry.library.as_str(), r"C:\Steam");
        // Downloads are listed without badges; the status stays neutral.
        assert!(matches!(entry.status, GameStatus::Installed));
    }

    #[test]
    fn game_name_prefers_installed_name() {
        let games = Mutex::new(vec![GameEntry {
            name: "Team Fortress 2".into(),
            app_id: 440,
            size_text: "45.2 GB".into(),
            library: r"C:\Steam".into(),
            status: GameStatus::Installed,
        }]);
        assert_eq!(find_game_name(&games, 440), "Team Fortress 2");
        // A game that is not installed yet falls back to its app id.
        assert_eq!(find_game_name(&games, 730), "Игра 730");
    }

    /// A real temp directory tree backing the status tests. The helpers
    /// under test canonicalize paths, so the library and the game
    /// executable must exist on disk. Removed on drop.
    struct GameFixture {
        root: PathBuf,
        game: InstalledGame,
        /// Path of the game executable inside the install directory.
        exe: PathBuf,
    }

    impl GameFixture {
        fn new(tag: &str, bytes_to_download: u64) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir()
                .join(format!("ruststeam-ui-{tag}-{}-{nanos}", std::process::id()));
            let exe_dir = root
                .join("steamapps")
                .join("common")
                .join("Team Fortress 2");
            std::fs::create_dir_all(&exe_dir).expect("create fixture library");
            let exe = exe_dir.join("tf_win64.exe");
            std::fs::write(&exe, b"").expect("write fixture exe");
            let game = InstalledGame {
                app_id: 440,
                name: "Team Fortress 2".to_string(),
                install_dir: "Team Fortress 2".to_string(),
                size_on_disk: 1024,
                last_played: None,
                library: root.clone(),
                bytes_to_download,
            };
            Self { root, game, exe }
        }
    }

    impl Drop for GameFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn updating_takes_precedence_over_running() {
        let fixture = GameFixture::new("updating", 4096);
        let running = vec![fixture.exe.clone()];
        assert!(matches!(
            game_status(&fixture.game, &running),
            GameStatus::Updating
        ));
    }

    #[test]
    fn running_takes_precedence_over_installed() {
        let fixture = GameFixture::new("running", 0);
        let running = vec![fixture.exe.clone()];
        assert!(matches!(
            game_status(&fixture.game, &running),
            GameStatus::Running
        ));
    }

    #[test]
    fn idle_game_is_installed() {
        let fixture = GameFixture::new("idle", 0);
        // A process outside the game directory never counts as "running".
        let notepad_dir = fixture.root.join("System32");
        std::fs::create_dir_all(&notepad_dir).expect("create notepad dir");
        let notepad = notepad_dir.join("notepad.exe");
        std::fs::write(&notepad, b"").expect("write notepad");
        assert!(matches!(
            game_status(&fixture.game, &[notepad]),
            GameStatus::Installed
        ));
        // Without any running process the game is installed too.
        assert!(matches!(
            game_status(&fixture.game, &[]),
            GameStatus::Installed
        ));
    }
}
