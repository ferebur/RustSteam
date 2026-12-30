//! UI layer: Slint-generated bindings and application wiring.
//!
//! The game and downloads lists are scanned in background threads so the UI
//! thread stays responsive; the results are delivered back through
//! [`slint::invoke_from_event_loop`]. Every scan uses a snapshot of the
//! Steam installation and optional games path settings. Search
//! filtering and display formatting are thin presentation logic here; all
//! Steam-specific logic lives in the `ruststeam` library crate.

mod catalog;
mod controller;
mod covers;
mod dialog;
mod fonts;
mod friends;
#[cfg(test)]
mod headless;
mod liquid;
mod news;
mod personal;
mod scanning;
mod storage;
mod theme;
mod tray;

use catalog::Catalog;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(test)]
use ruststeam::profile::Profile;
use ruststeam::settings::{CardHover, Settings};
use ruststeam::steam::discovery::{discover_for_settings, games_library_root, DiscoveryError};
use ruststeam::steam::downloads::{scan_download_queue, ActiveDownload, DownloadQueue};
use ruststeam::steam::launch::{open_downloads, open_game_details, CHAT_MODE};
use ruststeam::steam::manifest::{scan_library, InstalledGame};
use ruststeam::steam::processes::running_app_id;
use ruststeam::steam::status::{game_status, pending_updates, GameStatus as CoreGameStatus};

slint::include_modules!();

/// Bytes in one megabyte.
const BYTES_PER_MB: u64 = 1_048_576;

/// Builds the application, wires UI logic and runs the event loop.
pub fn run() -> Result<(), slint::PlatformError> {
    let backend = slint::BackendSelector::new().backend_name("winit".into());
    // Keep idle memory low. Preserve explicit Slint renderer overrides and
    // allow a GPU opt-in on machines where software scrolling is too costly.
    let gpu = std::env::args_os().skip(1).any(|arg| arg == "--gpu");
    let backend = if gpu {
        backend.renderer_name("femtovg".into())
    } else if std::env::var_os("SLINT_BACKEND").is_none() {
        backend.renderer_name("software".into())
    } else {
        backend
    };
    #[cfg(windows)]
    let backend = backend.with_winit_window_attributes_hook(|attributes| {
        use slint::winit_030::winit::platform::windows::{
            IconExtWindows, WindowAttributesExtWindows,
        };
        use slint::winit_030::winit::window::Icon;

        // Windows substitutes a generic caption icon when the small icon is unset.
        // Keep the large taskbar icon from the executable's first resource.
        match (
            Icon::from_rgba(vec![0; 16 * 16 * 4], 16, 16),
            Icon::from_resource(1, None),
        ) {
            (Ok(blank), Ok(logo)) => attributes
                .with_window_icon(Some(blank))
                .with_taskbar_icon(Some(logo)),
            (Err(err), _) | (_, Err(err)) => {
                ruststeam::log::log_error(&format!("Не удалось настроить значки окна: {err}"));
                attributes
            }
        }
    });
    backend.select()?;
    let app = AppWindow::new()?;
    app.set_glass_blur_supported(gpu);
    app.set_qa_profile(cfg!(feature = "qa-profile"));
    liquid::wire(&app);
    controller::wire(&app);
    dialog::wire(&app);
    friends::wire(&app);

    let settings = Arc::new(Mutex::new(Settings::default()));
    let all_games = SharedLibrary::default();
    let _tray = tray::wire(&app, &all_games);
    {
        let weak = app.as_weak();
        let settings = Arc::clone(&settings);
        app.on_tray_requested(move |enabled| {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_settings_busy() {
                sync_visual_settings(&app, &settings, VisualSetting::Tray(enabled));
            }
        });
    }
    let writer = personal::wire(
        &app,
        &all_games,
        settings_file_path().with_file_name("profile.txt"),
    )?;
    covers::wire(&app, &all_games)?;
    wire_commands(&app, &all_games);
    news::wire(&app, &all_games);

    // Re-selecting a tab also requests a fresh snapshot, without idle polling.
    {
        let app_weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        let settings = Arc::clone(&settings);
        app.on_nav_clicked(move |section| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            select_section(&app, section);
            if section == Section::Storage {
                app.invoke_load_drives();
            }
            if app.get_settings_busy() {
                return;
            }
            match section {
                Section::Home | Section::Library | Section::Storage if !app.get_library_busy() => {
                    refresh_library(&app_weak, &all_games, &settings, LibraryAction::Refresh);
                }
                Section::Downloads => {
                    refresh_downloads(&app, &settings, &all_games);
                    app.invoke_news_requested(false);
                }
                _ => {}
            }
        });
    }

    {
        let weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        let settings = Arc::clone(&settings);
        app.on_update_all_clicked(move || {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_library_busy() && !app.get_settings_busy() {
                refresh_library(&weak, &all_games, &settings, LibraryAction::OpenDownloads);
            }
        });
    }

    // The downloads toolbar button rescans the active downloads.
    {
        let all_games = Arc::clone(&all_games);
        let app_weak = app.as_weak();
        let settings = Arc::clone(&settings);
        app.on_downloads_refresh_requested(move || {
            if let Some(app) = app_weak.upgrade() {
                refresh_downloads(&app, &settings, &all_games);
            }
        });
    }

    {
        let weak = app.as_weak();
        let all_games = Arc::clone(&all_games);
        let settings = Arc::clone(&settings);
        app.on_path_requested(move |field, input, reset| {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_settings_busy() {
                sync_settings(
                    &app,
                    &all_games,
                    &settings,
                    Some((field, input.to_string(), reset)),
                );
            }
        });
    }

    {
        let weak = app.as_weak();
        let settings = Arc::clone(&settings);
        app.on_card_hover_requested(move |index| {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_settings_busy() {
                sync_visual_settings(
                    &app,
                    &settings,
                    VisualSetting::Hover(CardHover::from_index(index)),
                );
            }
        });
    }
    {
        let weak = app.as_weak();
        let settings = Arc::clone(&settings);
        app.on_liquid_glass_requested(move |enabled| {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_settings_busy() {
                sync_visual_settings(&app, &settings, VisualSetting::Glass(enabled));
            }
        });
    }
    {
        let weak = app.as_weak();
        let settings = Arc::clone(&settings);
        app.on_friends_requested(move |enabled| {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_settings_busy() {
                sync_visual_settings(&app, &settings, VisualSetting::Friends(enabled));
            }
        });
    }
    {
        let weak = app.as_weak();
        let settings = Arc::clone(&settings);
        app.on_visual_reset_requested(move || {
            let Some(app) = weak.upgrade() else { return };
            if !app.get_settings_busy() {
                sync_visual_settings(&app, &settings, VisualSetting::Reset);
            }
        });
    }

    sync_settings(&app, &all_games, &settings, None);
    let result = app.run();
    app.invoke_dismiss_scan();
    writer.finish();
    result
}

type SharedLibrary = Arc<Mutex<Catalog>>;

/// A different running title is not confirmation of this request. Expiry
/// means the client did not see the expected ID, not that the game crashed.
fn observe_launch(app: &AppWindow, current: Option<u32>, polled: bool) {
    let requested = app.get_expected_launch() as u32;
    if requested == 0 {
        return;
    }
    if current == Some(requested) {
        app.set_expected_launch(0);
        app.set_launch_checks(0);
    } else if polled && app.get_launch_checks() == 0 {
        app.set_expected_launch(0);
        app.set_status_hint(
            "Steam пока не подтвердил запуск игры. Проверьте сообщения в окне Steam.".into(),
        );
    }
}

fn select_section(app: &AppWindow, section: Section) {
    if app.get_active_section() == section {
        return;
    }
    if app.get_active_section() == Section::Storage {
        app.invoke_dismiss_scan();
    }
    if app.get_active_section() == Section::Home {
        app.set_editing_home(false);
        app.set_home_data(HomeData::default());
    }
    app.set_active_section(section);
    if section == Section::Home {
        // Show the current snapshot immediately while a fresh scan runs.
        app.invoke_rebuild();
    }
}

fn wire_palette(app: &AppWindow, library: &SharedLibrary) {
    use ruststeam::search::{matches_query, other_layout};
    use Destination::*;
    const COMMANDS: &[(Destination, &str, &str)] = &[
        (Library, "Библиотека", "library игры games"),
        (Favorites, "Избранное", "favorites favourites любимые"),
        (Home, "Главная", "home dashboard виджеты блоки"),
        (Downloads, "Загрузки", "downloads обновления updates"),
        (Storage, "Хранилище", "storage диск место disk"),
        (Hidden, "Скрытые", "hidden"),
        (Chat, "Друзья", "friends chat сообщения"),
        (Settings, "Настройки", "settings параметры оформление темы"),
    ];
    let shared = library.clone();
    let weak = app.as_weak();
    app.on_find_commands(move |input| {
        let friends = weak.upgrade().is_some_and(|app| app.get_friends_enabled());
        let catalog = lock_games(&shared);
        let query = input.trim().to_lowercase();
        let find = |q: &str| {
            let mut rows = Vec::new();
            for &(destination, title, aliases) in COMMANDS {
                if destination == Chat && !friends {
                    continue;
                }
                if matches_query(title, q) || matches_query(aliases, q) {
                    rows.push(CommandRow {
                        destination,
                        title: title.into(),
                        app_id: 0,
                    });
                }
            }
            for name in catalog.profile.collections.keys() {
                if matches_query(name, q) {
                    rows.push(CommandRow {
                        destination: CollectionPage,
                        title: name.as_str().into(),
                        app_id: 0,
                    });
                }
            }
            rows
        };
        let mut rows = find(&query);
        if rows.is_empty() {
            if let Some(other) = other_layout(&query) {
                rows = find(&other);
            }
        }
        if !query.is_empty() {
            rows.extend(
                catalog
                    .visible(Scope::All, "", Filter::All, &query)
                    .into_iter()
                    .map(|game| CommandRow {
                        destination: Launch,
                        title: game.name.as_str().into(),
                        app_id: game.app_id as i32,
                    }),
            );
        }
        slint::ModelRc::new(slint::VecModel::from(rows))
    });
}

fn wire_commands(app: &AppWindow, library: &SharedLibrary) {
    wire_palette(app, library);
    let weak = app.as_weak();
    let shared = library.clone();
    app.on_refresh_art(move || {
        if let Some(app) = weak.upgrade() {
            personal::reset_art(&app, &lock_games(&shared));
        }
    });
    let weak = app.as_weak();
    app.on_cover_folder(move || {
        if let Some(app) = weak.upgrade() {
            dispatch(&app, || {
                let folder = settings_file_path().with_file_name("covers");
                std::fs::create_dir_all(&folder)
                    .map_err(|e| format!("Не удалось создать папку обложек: {e}"))?;
                open_directory(&folder)
            });
        }
    });
    let weak = app.as_weak();
    let shared = library.clone();
    app.on_check_running(move || {
        let Some(app) = weak.upgrade() else { return };
        if app.get_checking_status() {
            return;
        }
        app.set_checking_status(true);
        let ui = app.as_weak();
        let games = shared.clone();
        let previous = lock_games(&games).running;
        let requested = app.get_expected_launch();
        if let Err(err) = std::thread::Builder::new()
            .name("game-status".into())
            .spawn(move || {
                let current = running_app_id();
                let _ = ui.upgrade_in_event_loop(move |app| {
                    app.set_checking_status(false);
                    if app.get_expected_launch() == requested {
                        observe_launch(&app, current, true);
                    }
                    // A full scan updates last played, badges and streaks only on transitions.
                    if current != previous
                        && !app.get_library_busy()
                        && !app.get_settings_busy()
                        && lock_games(&games).running == previous
                        && matches!(app.get_active_section(), Section::Library | Section::Home)
                    {
                        app.invoke_nav_clicked(app.get_active_section());
                    }
                });
            })
        {
            app.set_checking_status(false);
            app.set_status_hint(format!("Не удалось проверить статус игры: {err}").into());
        }
    });
    let weak = app.as_weak();
    app.on_update_clicked(move |id| {
        if let Some(app) = weak.upgrade() {
            dispatch(&app, move || {
                open_game_details(id as u32).map_err(|e| e.to_string())?;
                Ok("Страница игры открывается в Steam.")
            });
        }
    });
    let weak = app.as_weak();
    let shared = library.clone();
    app.on_open_folder(move |id| {
        let Some(app) = weak.upgrade() else { return };
        let (game, local) = {
            let catalog = lock_games(&shared);
            let Some(game) = catalog.game(id as u32).cloned() else {
                return;
            };
            (game, catalog.local(id as u32).is_some())
        };
        dispatch(&app, move || {
            if local {
                if !game.library.is_dir() {
                    return Err("Папка игры недоступна.".into());
                }
                return open_directory(&game.library);
            }
            let path =
                installation_folder(&game).map_err(|_| "Папка игры недоступна.".to_string())?;
            open_directory(&path)
        });
    });
}

fn open_directory(path: &std::path::Path) -> Result<&'static str, String> {
    std::process::Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map_err(|e| format!("Не удалось открыть папку: {e}"))?;
    Ok("")
}

fn installation_folder(game: &InstalledGame) -> std::io::Result<PathBuf> {
    let common = game.library.join("steamapps").join("common");
    let dir = std::path::Path::new(&game.install_dir);
    if dir.components().count() != 1 || dir.file_name().is_none() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let path = common.join(dir);
    let common = common.canonicalize()?;
    let resolved = path.canonicalize()?;
    if !resolved.starts_with(&common) || resolved == common || !resolved.is_dir() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

pub(crate) fn dispatch(
    app: &AppWindow,
    action: impl FnOnce() -> Result<&'static str, String> + Send + 'static,
) {
    let weak = app.as_weak();
    if let Err(err) = std::thread::Builder::new().spawn(move || {
        let message = action().map(String::from).unwrap_or_else(|message| {
            ruststeam::log::log_error(&message);
            message
        });
        let _ = weak.upgrade_in_event_loop(move |app| app.set_status_hint(message.into()));
    }) {
        app.set_status_hint(format!("Не удалось выполнить действие: {err}").into());
    }
}

type SharedSettings = Arc<Mutex<Settings>>;

/// Load on startup or persist one path. Only one operation may be in flight.
fn sync_settings(
    app: &AppWindow,
    all_games: &SharedLibrary,
    settings: &SharedSettings,
    change: Option<(PathSetting, String, bool)>,
) {
    app.set_settings_busy(true);
    let weak = app.as_weak();
    let settings = Arc::clone(settings);
    let all_games = Arc::clone(all_games);
    let mut next = lock_settings(&settings).clone();
    if let Err(err) = std::thread::Builder::new().spawn(move || {
        let file = settings_file_path();
        let executable = change.is_none().then(std::env::current_exe);
        let profile = change
            .is_none()
            .then(|| ruststeam::data::open_profile(&file.with_file_name("profile.txt")));
        let field = change.as_ref().map(|(field, ..)| *field);
        let result = match change {
            None => Settings::load(&file).map_err(|err| {
                format!("Не удалось прочитать настройки: {err}. Действует автопоиск.")
            }),
            Some((field, text, reset)) => update_path(&mut next, field, &text, reset)
                .and_then(|()| {
                    next.save(&file)
                        .map_err(|err| format!("Не удалось сохранить настройки: {err}"))
                })
                .map(|()| next),
        };
        if let Err(message) = &result {
            ruststeam::log::log_error(message);
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else { return };
            app.set_settings_busy(false);
            if let Some(executable) = executable {
                app.set_executable_location(match executable {
                    Ok(path) => path_text(Some(&path)),
                    Err(_) => "Путь к приложению недоступен".into(),
                });
            }
            if let Some(profile) = profile {
                match profile {
                    Ok((profile, path)) => {
                        personal::show_location(&app, &path);
                        let mut catalog = lock_games(&all_games);
                        catalog.profile_file = Some(path);
                        personal::initialize(&app, &mut catalog, profile);
                        drop(catalog);
                        if app.get_active_section() == Section::Storage {
                            app.invoke_restore_scan();
                        }
                    }
                    Err(err) => app.set_profile_error(
                        format!("Профиль не прочитан. Изменения отключены: {err}").into(),
                    ),
                }
            }
            let rescan = field.is_none() || result.is_ok();
            match result {
                Ok(next) => {
                    // Preserve any unsaved text in the other field.
                    if field != Some(PathSetting::Games) {
                        app.set_steam_path_text(path_text(next.steam_path.as_deref()));
                    }
                    if field != Some(PathSetting::Steam) {
                        app.set_games_path_text(path_text(next.games_path.as_deref()));
                    }
                    let message = match field {
                        None => "",
                        Some(PathSetting::Steam) if next.steam_path.is_none() => {
                            "Включён автоматический поиск Steam."
                        }
                        Some(PathSetting::Games) if next.games_path.is_none() => {
                            "Игры ищутся по списку библиотек Steam."
                        }
                        Some(PathSetting::Steam) => "Каталог Steam сохранён.",
                        Some(PathSetting::Games) => "Каталог игр сохранён.",
                    };
                    app.set_settings_hint(message.into());
                    app.set_card_hover_index(next.card_hover.index());
                    app.set_liquid_glass(next.liquid_glass);
                    app.set_friends_enabled(next.experimental_friends);
                    app.set_tray_enabled(next.close_to_tray);
                    if field.is_none()
                        && next.experimental_friends
                        && std::env::args_os().skip(1).any(|arg| arg == CHAT_MODE)
                    {
                        app.set_friends_open(true);
                    }
                    *lock_settings(&settings) = next;
                }
                Err(message) => app.set_settings_hint(message.into()),
            }
            if rescan || matches!(app.get_active_section(), Section::Library | Section::Home) {
                refresh_library(
                    &app.as_weak(),
                    &all_games,
                    &settings,
                    LibraryAction::Refresh,
                );
            }
            if app.get_active_section() == Section::Downloads {
                refresh_downloads(&app, &settings, &all_games);
            }
        });
    }) {
        app.set_settings_busy(false);
        app.set_settings_hint(format!("Не удалось запустить обработку настроек: {err}").into());
    }
}

enum VisualSetting {
    Hover(CardHover),
    Glass(bool),
    Friends(bool),
    Tray(bool),
    Reset,
}

/// Share the settings-busy guard with path edits, but do not rescan Steam
/// or change the strict versioned profile for a visual preference.
fn sync_visual_settings(app: &AppWindow, settings: &SharedSettings, change: VisualSetting) {
    app.set_settings_busy(true);
    let weak = app.as_weak();
    let state = Arc::clone(settings);
    let mut next = lock_settings(settings).clone();
    match change {
        VisualSetting::Hover(effect) => next.card_hover = effect,
        VisualSetting::Glass(enabled) => next.liquid_glass = enabled,
        VisualSetting::Friends(enabled) => next.experimental_friends = enabled,
        VisualSetting::Tray(enabled) => next.close_to_tray = enabled,
        VisualSetting::Reset => {
            next.card_hover = CardHover::None;
            next.liquid_glass = false;
        }
    }
    if let Err(err) = std::thread::Builder::new().spawn(move || {
        let result = next.save(&settings_file_path());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else { return };
            app.set_settings_busy(false);
            if let Err(err) = result {
                let saved = lock_settings(&state);
                app.set_card_hover_index(saved.card_hover.index());
                app.set_liquid_glass(saved.liquid_glass);
                app.set_friends_enabled(saved.experimental_friends);
                app.set_status_hint(format!("Не удалось сохранить настройки: {err}").into());
            } else {
                app.set_card_hover_index(next.card_hover.index());
                app.set_liquid_glass(next.liquid_glass);
                app.set_friends_enabled(next.experimental_friends);
                app.set_tray_enabled(next.close_to_tray);
                *lock_settings(&state) = next;
            }
        });
    }) {
        app.set_settings_busy(false);
        let saved = lock_settings(settings);
        app.set_card_hover_index(saved.card_hover.index());
        app.set_liquid_glass(saved.liquid_glass);
        app.set_friends_enabled(saved.experimental_friends);
        app.set_status_hint(format!("Не удалось сохранить настройки: {err}").into());
    }
}

fn update_path(
    settings: &mut Settings,
    field: PathSetting,
    input: &str,
    reset: bool,
) -> Result<(), String> {
    let path = if reset {
        None
    } else {
        let input = input.trim();
        let input = input
            .strip_prefix('"')
            .and_then(|path| path.strip_suffix('"'))
            .unwrap_or(input);
        if input.is_empty() {
            return Err("Введите путь или нажмите «Сбросить».".into());
        }
        let path = PathBuf::from(input);
        match field {
            PathSetting::Steam if !Settings::looks_like_steam_root(&path) => {
                return Err("В каталоге Steam должна быть папка steamapps.".into());
            }
            PathSetting::Games if games_library_root(&path).is_none() => {
                return Err("Укажите полный путь к библиотеке Steam, папке steamapps или steamapps\\common.".into());
            }
            _ => {}
        }
        Some(path)
    };
    match field {
        PathSetting::Steam => settings.steam_path = path,
        PathSetting::Games => settings.games_path = path,
    }
    Ok(())
}

fn path_text(path: Option<&std::path::Path>) -> slint::SharedString {
    path.map(|path| path.to_string_lossy().as_ref().into())
        .unwrap_or_default()
}

fn lock_games(all_games: &SharedLibrary) -> std::sync::MutexGuard<'_, Catalog> {
    all_games.lock().unwrap_or_else(|err| err.into_inner())
}

/// The UI replaces the complete settings snapshot after a successful save.
fn lock_settings(settings: &Mutex<Settings>) -> std::sync::MutexGuard<'_, Settings> {
    settings.lock().unwrap_or_else(|err| err.into_inner())
}

/// A missing profile root must not prevent the window from opening.
fn settings_file_path() -> PathBuf {
    Settings::default_path().unwrap_or_else(|_| {
        let folder = if cfg!(feature = "qa-profile") {
            "RustSteam-QA"
        } else {
            "RustSteam"
        };
        std::env::temp_dir().join(folder).join("settings.ini")
    })
}

/// Use up to two Unicode initials without allocating an uppercase title.
fn initials(name: &str) -> slint::SharedString {
    name.split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .flat_map(char::to_uppercase)
        .take(2)
        .collect::<String>()
        .into()
}

/// Maps an installed game to its display representation. The status badge
/// comes from the pure [`game_status`] logic: running (per Steam's
/// `RunningAppID`), needs update, recently updated or installed. `now_unix`
/// is passed in so the two-hour "Обновлено" window stays testable.
fn to_game_entry(game: &InstalledGame, running_app_id: Option<u32>, now_unix: u64) -> GameEntry {
    GameEntry {
        name: game.name.clone().into(),
        app_id: game.app_id as i32,
        size_text: format_size(game.size_on_disk).into(),
        initials: initials(&game.name),
        progress: 0,
        status: badge_status(game_status(
            game.app_id,
            game.state_flags,
            game.last_updated,
            running_app_id,
            now_unix,
        )),
        ..Default::default()
    }
}

/// Maps the core game status onto the Slint badge enum.
fn badge_status(status: CoreGameStatus) -> GameStatus {
    match status {
        CoreGameStatus::Running => GameStatus::Running,
        CoreGameStatus::NeedsUpdate => GameStatus::NeedsUpdate,
        CoreGameStatus::Updated => GameStatus::Updated,
        CoreGameStatus::Installed => GameStatus::Installed,
    }
}

enum LibraryAction {
    Refresh,
    OpenDownloads,
}

/// Scans all libraries for the installed games in a background thread,
/// honouring the Steam path override, and pushes the result into the UI
/// model. The resolved Steam root is shown in the Settings section.
fn refresh_library(
    app: &slint::Weak<AppWindow>,
    all_games: &SharedLibrary,
    settings: &SharedSettings,
    action: LibraryAction,
) {
    let Some(window) = app.upgrade() else {
        return;
    };
    window.set_library_busy(true);
    let app = app.clone();
    let all_games = Arc::clone(all_games);
    let settings = Arc::clone(settings);
    let snapshot = lock_settings(&settings).clone();
    std::thread::spawn(move || {
        let downloads = match action {
            LibraryAction::Refresh => None,
            LibraryAction::OpenDownloads => Some(open_downloads()),
        };
        let scanned = discover_for_settings(&snapshot)
            .inspect_err(|err| ruststeam::log::log_error(&format!("Не удалось найти игры: {err}")))
            .map(|folders| {
                let scan = scan_library(&folders.libraries);
                // One registry read and one timestamp for the whole list,
                // taken after the manifest scan so the status is as fresh as
                // possible.
                let running_app_id = running_app_id();
                let now_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|since_epoch| since_epoch.as_secs())
                    .unwrap_or(0);
                let pending = pending_updates(&scan.games, running_app_id);
                let streaks = ruststeam::streaks::refresh(
                    &settings_file_path().with_file_name("streaks.txt"),
                    &scan.games,
                    running_app_id,
                    now_unix,
                )
                .inspect_err(|err| {
                    ruststeam::log::log_error(&format!("Не удалось обновить серии игр: {err}"))
                });
                (folders, scan, running_app_id, now_unix, pending, streaks)
            });
        // Deliver the result to the UI thread. An error here means the
        // event loop is already gone, i.e. the app is shutting down.
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app.upgrade() else {
                return;
            };
            if *lock_settings(&settings) != snapshot {
                return;
            }
            app.set_library_busy(false);
            app.set_games_root_text(match snapshot.games_path.as_deref() {
                Some(path) => path_text(Some(path)),
                None => "Поиск по библиотекам Steam".into(),
            });
            if let Some(result) = downloads {
                app.set_status_hint(match result {
                    Ok(()) => "Подтвердите обновления в разделе «Загрузки» Steam.".into(),
                    Err(err) => err.to_string().into(),
                });
            }
            if scanned.is_err() {
                app.set_steam_game_running(false);
                app.set_pending_updates(-1);
                {
                    let mut catalog = lock_games(&all_games);
                    catalog.running = None;
                    catalog.replace_scan(Vec::new());
                    catalog.now = personal::now();
                    catalog.remaining.clear();
                    storage::populate(&app, &catalog);
                }
                app.invoke_rebuild();
                app.set_steam_root_text("Не удалось определить каталог Steam.".into());
            }
            match scanned {
                Ok((folders, scan, running_app_id, now_unix, pending, streaks)) => {
                    let running = scan
                        .games
                        .iter()
                        .any(|game| Some(game.app_id) == running_app_id);
                    app.set_steam_game_running(running);
                    observe_launch(&app, running_app_id, false);
                    app.set_pending_updates(i32::try_from(pending).unwrap_or(i32::MAX));
                    app.set_steam_root_text(path_text(folders.steam_root.as_deref()));
                    match folders.warning {
                        Some(DiscoveryError::GamesPathInvalid { .. }) => {
                            app.set_games_root_text("Каталог недоступен. Используются библиотеки Steam.".into());
                        }
                        Some(_) => app.set_steam_root_text("Список библиотек Steam недоступен. Поиск только в указанном каталоге игр.".into()),
                        None => {}
                    }
                    let empty;
                    {
                        let mut catalog = lock_games(&all_games);
                        catalog.running = running_app_id;
                        catalog.now = now_unix;
                        if let Ok(active) = streaks {
                            catalog.streaks = active;
                        }
                        catalog.replace_scan(scan.games);
                        empty = catalog.games.is_empty();
                        storage::populate(&app, &catalog);
                        catalog.remaining = scan.remaining;
                        if catalog.root != folders.steam_root || catalog.root.is_none() {
                            catalog.root = folders.steam_root;
                            personal::reset_art(&app, &catalog);
                        }
                    }
                    app.set_library_hint(if empty {
                        "В библиотеках нет установленных игр.".into()
                    } else {
                        "".into()
                    });
                    app.invoke_rebuild();
                }
                Err(DiscoveryError::SteamNotFound) => {
                    app.set_library_hint("Steam не найден на этом компьютере.".into());
                }
                Err(err) => {
                    let message = format!("Не удалось найти игры: {err}");
                    app.set_library_hint(message.into());
                }
            }
            app.invoke_news_requested(false);
        });
    });
}

/// Scans all libraries for active downloads in a background thread and
/// pushes the result into the UI model. The name and the progress come from
/// the game's manifest, so the rows are correct even for games that are not
/// installed yet.
fn refresh_downloads(app: &AppWindow, settings: &SharedSettings, all_games: &SharedLibrary) {
    let all_games = Arc::clone(all_games);
    if app.get_downloads_busy() || app.get_settings_busy() {
        return;
    }
    app.set_downloads_busy(true);
    let app = app.as_weak();
    let settings = Arc::clone(settings);
    let snapshot = lock_settings(&settings).clone();
    std::thread::spawn(move || {
        let scanned = discover_for_settings(&snapshot)
            .inspect_err(|err| {
                ruststeam::log::log_error(&format!("Не удалось проверить загрузки: {err}"))
            })
            .map(|folders| {
                let mut queue = scan_download_queue(&folders.libraries, running_app_id());
                let catalog = lock_games(&all_games);
                for (id, name) in queue
                    .active
                    .iter_mut()
                    .map(|g| (g.app_id, &mut g.name))
                    .chain(queue.waiting.iter_mut().map(|g| (g.app_id, &mut g.name)))
                {
                    if let Some(design) = catalog
                        .profile
                        .designs
                        .get(&id)
                        .filter(|d| !d.title.is_empty())
                    {
                        name.clone_from(&design.title);
                    }
                }
                queue
            });
        // Deliver the result to the UI thread. An error here means the
        // event loop is already gone, i.e. the app is shutting down.
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app.upgrade() else {
                return;
            };
            app.set_downloads_busy(false);
            if *lock_settings(&settings) != snapshot {
                if matches!(app.get_active_section(), Section::Downloads) {
                    refresh_downloads(&app, &settings, &all_games);
                }
                return;
            }
            if scanned.is_err() {
                app.set_download_entries(slint::ModelRc::default());
                app.set_active_downloads(0);
                app.set_remaining_text(Default::default());
            }
            match scanned {
                Ok(queue) => show_download_queue(&app, &queue),
                Err(DiscoveryError::SteamNotFound) => {
                    app.set_downloads_hint("Steam не найден на этом компьютере.".into());
                }
                Err(err) => {
                    let message = format!("Не удалось проверить загрузки: {err}");
                    app.set_downloads_hint(message.into());
                }
            }
        });
    });
}

fn show_download_queue(app: &AppWindow, queue: &DownloadQueue) {
    app.set_active_downloads(queue.active.len() as i32);
    app.set_pending_updates(queue.waiting.len() as i32);
    app.set_remaining_text(format_size(queue.remaining()).into());
    let mut entries: Vec<_> = queue.active.iter().map(to_download_entry).collect();
    entries.extend(queue.waiting.iter().map(|game| GameEntry {
        name: game.name.as_str().into(),
        app_id: game.app_id as i32,
        initials: initials(&game.name),
        status: GameStatus::NeedsUpdate,
        ..Default::default()
    }));
    app.set_downloads_hint(if entries.is_empty() {
        "Нет активных загрузок и ожидающих обновлений.".into()
    } else {
        Default::default()
    });
    app.set_download_entries(slint::ModelRc::new(slint::VecModel::from(entries)));
}

/// Maps an active download to its display representation. Downloads are
/// listed in their own section without status badges, so the status is set
/// to the neutral `Installed`; `size_text` carries the progress.
fn to_download_entry(download: &ActiveDownload) -> GameEntry {
    GameEntry {
        name: download.name.clone().into(),
        app_id: download.app_id as i32,
        size_text: format!(
            "{} из {}",
            format_size(download.downloaded_bytes),
            format_size(download.total_bytes)
        )
        .into(),
        initials: initials(&download.name),
        progress: progress_percent(download.downloaded_bytes, download.total_bytes),
        status: GameStatus::Installed,
        ..Default::default()
    }
}

/// Use one bounded value for both the label and the progress bar.
fn progress_percent(downloaded: u64, total: u64) -> i32 {
    (u128::from(downloaded) * 100)
        .checked_div(u128::from(total))
        .unwrap_or(0)
        .min(100) as i32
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
    } else if (1..1024).contains(&bytes) {
        format!("{bytes} B")
    } else {
        format!("{} KB", bytes / 1_024)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        badge_status, format_size, initials, progress_percent, to_download_entry, to_game_entry,
        update_path, GameEntry, GameStatus, PathSetting, Settings, BYTES_PER_MB,
    };
    use ruststeam::steam::downloads::ActiveDownload;
    use ruststeam::steam::manifest::InstalledGame;
    use ruststeam::steam::status::GameStatus as CoreGameStatus;
    use std::path::PathBuf;

    /// Fixed "now" for the status tests.
    const NOW: u64 = 1_800_000_000;

    #[test]
    fn formats_sizes() {
        assert_eq!(format_size(0), "0 KB");
        assert_eq!(format_size(13), "13 B");
        assert_eq!(format_size(2_048), "2 KB");
        assert_eq!(format_size(BYTES_PER_MB), "1 MB");
        assert_eq!(format_size(512 * BYTES_PER_MB), "512 MB");
        assert_eq!(format_size(1_073_741_824), "1.0 GB");
        assert_eq!(format_size(48_573_243_456), "45.2 GB");
    }

    #[test]
    fn tile_initials_support_unicode_and_punctuation() {
        assert_eq!(initials("  ночной   поезд II "), "НП");
        assert_eq!(initials("Portal"), "P");
        assert_eq!(initials("Half-Life 2"), "H2");
        assert_eq!(initials("..."), "");
    }

    #[test]
    fn matches_only_the_title_including_digits() {
        use ruststeam::search::matches_query;
        let game = GameEntry {
            name: "7 Days to Die".into(),
            app_id: 251570,
            ..Default::default()
        };
        assert!(matches_query(&game.name, ""));
        assert!(matches_query(&game.name, "days to"));
        assert!(matches_query(&game.name, "7"));
        assert!(!matches_query(&game.name, "251570"));
        assert!(!matches_query(&game.name, "251"));
    }

    #[test]
    fn applying_and_resetting_a_directory_only_changes_the_selected_setting() {
        let root = std::env::temp_dir().join(format!("ruststeam-ui-paths-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let library = root.join("My Games");
        let common = library.join("steamapps").join("common");
        std::fs::create_dir_all(&common).unwrap();
        let steam = root.join("Steam");
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        let mut settings = Settings::default();
        update_path(
            &mut settings,
            PathSetting::Steam,
            &steam.to_string_lossy(),
            false,
        )
        .unwrap();
        let pasted = format!("  \"{}\" ", common.display());
        update_path(&mut settings, PathSetting::Games, &pasted, false).unwrap();
        assert_eq!(settings.games_path.as_ref(), Some(&common));
        assert_eq!(settings.steam_path.as_ref(), Some(&steam));

        assert!(update_path(&mut settings, PathSetting::Games, "", false).is_err());
        assert!(update_path(
            &mut settings,
            PathSetting::Games,
            &root.to_string_lossy(),
            false
        )
        .is_err());
        assert_eq!(settings.games_path.as_ref(), Some(&common));
        update_path(&mut settings, PathSetting::Games, "", true).unwrap();
        assert_eq!(settings.games_path, None);
        assert_eq!(settings.steam_path.as_ref(), Some(&steam));
        update_path(&mut settings, PathSetting::Games, &pasted, false).unwrap();
        update_path(&mut settings, PathSetting::Steam, "", true).unwrap();
        assert_eq!(settings.steam_path, None);
        assert_eq!(settings.games_path.as_ref(), Some(&common));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn download_entry_shows_progress() {
        let download = ActiveDownload {
            app_id: 730,
            name: "Counter-Strike 2".to_string(),
            library: PathBuf::from(r"C:\Steam"),
            downloaded_bytes: 1_073_741_824,
            total_bytes: 4_294_967_296,
        };
        let entry = to_download_entry(&download);
        assert_eq!(entry.name.as_str(), "Counter-Strike 2");
        assert_eq!(entry.app_id, 730);
        assert_eq!(entry.size_text.as_str(), "1.0 GB из 4.0 GB");
        assert_eq!(entry.progress, 25);
        // Downloads are listed without badges; the status stays neutral.
        assert!(matches!(entry.status, GameStatus::Installed));
    }

    #[test]
    fn progress_is_clamped_and_handles_unknown_total() {
        assert_eq!(progress_percent(0, 0), 0);
        assert_eq!(
            progress_percent(512 * BYTES_PER_MB, 1024 * BYTES_PER_MB),
            50
        );
        assert_eq!(progress_percent(2_048, 1_024), 100);
        assert_eq!(progress_percent(u64::MAX, u64::MAX), 100);
    }

    /// Builds an installed game with the given `StateFlags` and
    /// `LastUpdated`; the other fields do not influence the status.
    fn installed_game(state_flags: u32, last_updated: u64) -> InstalledGame {
        InstalledGame {
            app_id: 440,
            name: "Team Fortress 2".to_string(),
            install_dir: "Team Fortress 2".to_string(),
            size_on_disk: 1024,
            last_played: None,
            library: PathBuf::from(r"C:\Steam"),
            bytes_to_download: 0,
            state_flags,
            last_updated,
        }
    }

    #[test]
    fn tray_shows_only_the_last_three_visible_games_in_time_order() {
        let mut catalog = super::Catalog::default();
        for id in 1..=6 {
            let mut game = installed_game(4, 0);
            game.app_id = id;
            game.name = format!("Game & {id}");
            game.last_played = (id != 6).then_some(u64::from(id));
            catalog.games.push(game);
        }
        catalog.profile.hidden.insert(5);
        catalog.streaks.insert(1, 30);
        assert_eq!(
            super::tray::recent(&catalog),
            vec![
                (4, "Game && 4".into()),
                (3, "Game && 3".into()),
                (2, "Game && 2".into())
            ]
        );
    }

    #[test]
    fn only_a_real_installation_child_can_be_opened_in_explorer() {
        let temp = std::env::temp_dir().join(format!("ruststeam-game-path-{}", std::process::id()));
        let path = temp.join("steamapps").join("common").join("Game & friends");
        std::fs::create_dir_all(&path).unwrap();
        let mut game = installed_game(4, NOW);
        game.library = temp.clone();
        game.install_dir = "Game & friends".into();
        assert_eq!(super::installation_folder(&game).unwrap(), path);
        for bad in ["..", r"..\Steam", r"C:\Windows", ".", "missing", ""] {
            game.install_dir = bad.into();
            assert!(super::installation_folder(&game).is_err());
        }
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn pending_count_uses_all_games_but_skips_running_and_existing_jobs() {
        let games: Vec<_> = [6, 6, 6, 4, 262, 518, 1030]
            .into_iter()
            .enumerate()
            .map(|(index, flags)| InstalledGame {
                app_id: index as u32 + 1,
                ..installed_game(flags, NOW)
            })
            .collect();
        assert_eq!(super::pending_updates(&games, Some(1)), 2);
        assert_eq!(super::pending_updates(&games, None), 3);
        assert_eq!(super::pending_updates(&games[3..], None), 0);
    }

    #[test]
    fn badge_status_maps_every_core_status() {
        assert!(matches!(
            badge_status(CoreGameStatus::Running),
            GameStatus::Running
        ));
        assert!(matches!(
            badge_status(CoreGameStatus::NeedsUpdate),
            GameStatus::NeedsUpdate
        ));
        assert!(matches!(
            badge_status(CoreGameStatus::Updated),
            GameStatus::Updated
        ));
        assert!(matches!(
            badge_status(CoreGameStatus::Installed),
            GameStatus::Installed
        ));
    }

    #[test]
    fn game_entry_status_follows_the_core_logic() {
        // Fully installed and updated a minute ago.
        let game = installed_game(4, NOW - 60);
        // Steam reports this game as running → running badge.
        assert!(matches!(
            to_game_entry(&game, Some(440), NOW).status,
            GameStatus::Running
        ));
        // Not running, updated within two hours → updated badge.
        assert!(matches!(
            to_game_entry(&game, None, NOW).status,
            GameStatus::Updated
        ));
        // Three hours later the update window has passed → installed badge.
        assert!(matches!(
            to_game_entry(&game, None, NOW + 3 * 3600).status,
            GameStatus::Installed
        ));
        // Update bits in StateFlags → needs-update badge, even when recent.
        let updating = installed_game(6, NOW - 60);
        assert!(matches!(
            to_game_entry(&updating, None, NOW).status,
            GameStatus::NeedsUpdate
        ));
    }

    #[test]
    fn completed_update_replaces_pending_badge_on_rescan() {
        let mut game = installed_game(6, NOW - 100_000);
        game.app_id = 570;
        game.name = "Dota 2".into();
        game.bytes_to_download = 1024;
        assert!(matches!(
            to_game_entry(&game, None, NOW).status,
            GameStatus::NeedsUpdate
        ));

        game.state_flags = 4;
        game.last_updated = NOW;
        assert!(matches!(
            to_game_entry(&game, None, NOW).status,
            GameStatus::Updated
        ));
        assert!(matches!(
            to_game_entry(&game, None, NOW + 7200).status,
            GameStatus::Installed
        ));
    }

    #[test]
    fn byte_counters_do_not_trigger_the_update_badge() {
        // Regression: `BytesToDownload` is the size of the current download
        // job, not a status signal. A game with leftover byte counters but
        // clean StateFlags stays "installed".
        let mut game = installed_game(4, NOW - 100_000);
        game.bytes_to_download = 4_831_838_208;
        assert!(matches!(
            to_game_entry(&game, None, NOW).status,
            GameStatus::Installed
        ));
    }
}
