//! Profile edits and library navigation. The UI applies edits immediately,
//! a single writer preserves their order and is drained when the window closes.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use ruststeam::home::Block;
use ruststeam::profile::{Profile, Style, ThemePreset};
use ruststeam::steam::manifest::InstalledGame;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use super::catalog::{last_played, spotlight, toggle, Catalog};
use super::{
    format_size, lock_games, path_text, to_game_entry, AppWindow, Art, Collection, Edit, GameEntry,
    HomeBlock, HomeData, HomeKind, HomeNote, Scope, Section, SharedLibrary,
};

enum WriteRequest {
    Changed,
    Finish,
}

pub(super) struct Writer {
    send: Sender<WriteRequest>,
    thread: JoinHandle<()>,
}

impl Writer {
    pub fn finish(self) {
        let _ = self.send.send(WriteRequest::Finish);
        if self.thread.join().is_err() {
            ruststeam::log::log_error("Не удалось завершить сохранение профиля.");
        }
    }
}

pub(super) fn wire(
    app: &AppWindow,
    library: &SharedLibrary,
    path: std::path::PathBuf,
) -> Result<Writer, slint::PlatformError> {
    wire_theme(app, library, path.with_file_name("theme.txt"));
    let (send, receive) = mpsc::channel::<WriteRequest>();
    let source = library.clone();
    let weak = app.as_weak();
    let thread = std::thread::Builder::new()
        .name("profile".into())
        .spawn(move || {
            while let Ok(WriteRequest::Changed) = receive.recv() {
                // Capture one snapshot per burst of edits. Closing the window
                // flushes even the last keystroke without waiting for the delay.
                let finishing = loop {
                    match receive.recv_timeout(Duration::from_millis(220)) {
                        Ok(WriteRequest::Changed) => continue,
                        Err(RecvTimeoutError::Timeout) => break false,
                        _ => break true,
                    }
                };
                let profile = lock_games(&source).profile.clone();
                let error = profile
                    .save(&path)
                    .err()
                    .map(|err| format!("Не удалось сохранить профиль: {err}"))
                    .unwrap_or_default();
                if !error.is_empty() {
                    ruststeam::log::log_error(&error);
                }
                let _ = weak.upgrade_in_event_loop(move |app| app.set_profile_error(error.into()));
                if finishing {
                    break;
                }
            }
        })
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;

    let weak = app.as_weak();
    let shared = library.clone();
    app.on_rebuild(move || {
        let Some(app) = weak.upgrade() else { return };
        render(&app, &lock_games(&shared));
    });

    let shared = library.clone();
    let weak = app.as_weak();
    app.on_details(move |id| {
        let Some(app) = weak.upgrade() else { return };
        let catalog = lock_games(&shared);
        let Some(game) = catalog.game(id as u32) else {
            return;
        };
        if app.get_active_section() == Section::Library {
            if let Some(index) = app
                .get_game_entries()
                .iter()
                .position(|row| row.app_id == id)
            {
                app.set_game_index(index as i32);
            }
        }
        app.set_selected_game(entry(&catalog, game));
        app.set_note_text(
            catalog
                .profile
                .notes
                .get(&game.app_id)
                .map(String::as_str)
                .unwrap_or_default()
                .into(),
        );
        app.set_details_open(true);
        collections(&app, &catalog);
    });

    let shared = library.clone();
    let weak = app.as_weak();
    let queue = send.clone();
    app.on_edit(move |action, id, value| {
        let Some(app) = weak.upgrade() else { return };
        let mut catalog = lock_games(&shared);
        if !catalog.editable {
            app.set_status_hint("Профиль недоступен для записи.".into());
            return;
        }
        let id = id as u32;
        let old_art = catalog.profile.show_art;
        let profile = &mut catalog.profile;
        match action {
            Edit::Favorite => toggle(&mut profile.favorites, id),
            Edit::Hide => {
                toggle(&mut profile.hidden, id);
                app.set_status_hint(
                    if profile.hidden.contains(&id) {
                        "Игра перенесена в «Скрытые»."
                    } else {
                        "Игра возвращена в библиотеку."
                    }
                    .into(),
                );
            }
            Edit::Member => {
                let Some(ids) = profile.collections.get_mut(value.as_str()) else {
                    return;
                };
                toggle(ids, id);
            }
            Edit::Create | Edit::CreatePinned => match profile.create_collection(value.as_str()) {
                Ok(name) => {
                    if action == Edit::CreatePinned {
                        profile.home.pinned = Some(name);
                    } else if id != 0 {
                        if let Some(ids) = profile.collections.get_mut(&name) {
                            ids.insert(id);
                        }
                    } else {
                        app.set_scope(Scope::Collection);
                        app.set_collection_name(name.into());
                        app.set_search_text(Default::default());
                        app.set_filter(super::Filter::All);
                        super::select_section(&app, Section::Library);
                    }
                    app.set_collection_editor(false);
                    app.set_collection_error(Default::default());
                }
                Err(message) => {
                    app.set_collection_error(message.into());
                    return;
                }
            },
            Edit::Delete => {
                profile.remove_collection(value.as_str());
                app.set_collection_name(Default::default());
                app.set_scope(Scope::All);
            }
            Edit::Note => {
                if profile
                    .notes
                    .get(&id)
                    .map(String::as_str)
                    .unwrap_or_default()
                    == value.as_str()
                {
                    return;
                }
                profile.set_note(id, value.as_str());
            }
            Edit::ToggleBlock => profile.home.toggle(id as usize),
            Edit::ToggleStart => profile.home.open_on_start = !profile.home.open_on_start,
            Edit::BlockUp => profile.home.move_by(id as usize, -1),
            Edit::BlockDown => profile.home.move_by(id as usize, 1),
            Edit::PinCollection => {
                profile.home.pinned = if value.is_empty() {
                    None
                } else if profile.collections.contains_key(value.as_str()) {
                    Some(value.to_string())
                } else {
                    return;
                };
            }
            Edit::ResetHome => profile.home = Default::default(),
            Edit::Preferences => {
                profile.style = Style {
                    font: app.get_font_index() as u8,
                    background: app.get_background_index() as u8,
                    spacing: app.get_spacing_index() as u8,
                    density: app.get_density_index() as u8,
                };
                profile.accent = app.get_accent_index() as u8;
                profile.theme = app.get_palette_index() as u8;
                profile.layout = app.get_layout_mode() as u8;
                profile.sort = app.get_sort_mode() as u8;
                profile.show_hero = app.get_show_hero();
                profile.show_art = app.get_show_art();
            }
            Edit::Reset => {
                profile.style = Style::default();
                profile.accent = 0;
                profile.theme = 0;
                profile.layout = 0;
                profile.sort = 0;
                profile.show_art = true;
                profile.show_hero = true;
                apply(&app, profile);
            }
        }
        if queue.send(WriteRequest::Changed).is_err() {
            app.set_profile_error("Не удалось передать профиль на сохранение.".into());
        }
        if old_art != profile.show_art {
            reset_art(&app, &catalog);
        }
        if action != Edit::Note {
            render(&app, &catalog);
        }
    });

    let weak = app.as_weak();
    app.on_surprise(move || {
        let Some(app) = weak.upgrade() else { return };
        let games = app.get_game_entries();
        let count = games.row_count();
        if count == 0 {
            return;
        }
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos() as usize;
        let index = seed % count;
        if let Some(game) = games.row_data(index) {
            app.invoke_details(game.app_id);
        }
    });

    Ok(Writer { send, thread })
}

pub(super) fn reset_art(app: &AppWindow, catalog: &Catalog) {
    app.global::<Art>()
        .invoke_reset(path_text(catalog.root.as_deref()), catalog.profile.show_art);
}

/// Apply a loaded profile once, leaving an already selected section alone.
pub(super) fn initialize(app: &AppWindow, catalog: &mut Catalog, profile: Profile) {
    apply(app, &profile);
    if profile.home.open_on_start
        && app.get_active_section() == Section::Library
        && app.get_scope() == Scope::All
        && app.get_search_text().is_empty()
    {
        app.set_active_section(Section::Home);
    }
    catalog.profile = profile;
    catalog.editable = true;
    app.set_editable(true);
    if app.get_active_section() == Section::Home {
        render(app, catalog);
    }
}

pub(super) fn apply(app: &AppWindow, profile: &Profile) {
    apply_theme(app, profile.preset());
    app.set_layout_mode(profile.layout.into());
    app.set_sort_mode(profile.sort.into());
    app.set_show_hero(profile.show_hero);
    app.set_show_art(profile.show_art);
}

fn apply_theme(app: &AppWindow, preset: ThemePreset) {
    app.set_accent_index(preset.accent.into());
    app.set_palette_index(preset.palette.into());
    app.set_font_index(preset.style.font.into());
    app.set_background_index(preset.style.background.into());
    app.set_spacing_index(preset.style.spacing.into());
    app.set_density_index(preset.style.density.into());
}

fn wire_theme(app: &AppWindow, library: &SharedLibrary, path: std::path::PathBuf) {
    let weak = app.as_weak();
    let shared = library.clone();
    app.on_transfer_theme(move |exporting| {
        let Some(app) = weak.upgrade() else { return };
        if !app.get_editable() || app.get_theme_busy() {
            return;
        }
        let preset = lock_games(&shared).profile.preset();
        let path = path.clone();
        let weak = app.as_weak();
        app.set_theme_busy(true);
        app.set_theme_message("Работа с файлом…".into());
        let task = std::thread::Builder::new()
            .name("theme".into())
            .spawn(move || {
                let result = if exporting {
                    preset.export(&path).map(|()| None)
                } else {
                    ThemePreset::import(&path).map(Some)
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    app.set_theme_busy(false);
                    let message = match result {
                        Ok(Some(theme)) if app.get_editable() => {
                            apply_theme(&app, theme);
                            app.invoke_edit(Edit::Preferences, 0, Default::default());
                            "Тема применена."
                        }
                        Ok(Some(_)) => "Профиль недоступен для записи.",
                        Ok(None) => "Тема сохранена в theme.txt.",
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            "Переименуйте существующий theme.txt перед экспортом."
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            "Файл theme.txt не найден."
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                            "Файл темы повреждён или версия не поддерживается."
                        }
                        Err(_) => "Ошибка доступа к файлу темы.",
                    };
                    app.set_theme_message(message.into());
                });
            });
        if task.is_err() {
            app.set_theme_busy(false);
            app.set_theme_message("Не удалось запустить обработку темы.".into());
        }
    });
}

fn entry(catalog: &Catalog, game: &InstalledGame) -> GameEntry {
    let mut entry = to_game_entry(game, catalog.running, catalog.now);
    entry.streak = catalog
        .streaks
        .get(&game.app_id)
        .copied()
        .unwrap_or_default() as i32;
    entry.favorite = catalog.profile.favorites.contains(&game.app_id);
    entry.hidden = catalog.profile.hidden.contains(&game.app_id);
    entry.last_played = last_played(game.last_played, catalog.now).into();
    entry.has_played = game.last_played.unwrap_or_default() > 0;
    entry
}

fn collections(app: &AppWindow, catalog: &Catalog) {
    let id = app.get_selected_game().app_id as u32;
    let items = catalog
        .profile
        .collections
        .iter()
        .map(|(name, ids)| Collection {
            name: name.as_str().into(),
            count: catalog.count(ids),
            member: ids.contains(&id),
        })
        .collect::<Vec<_>>();
    app.set_collections(ModelRc::new(VecModel::from(items)));
}

fn render(app: &AppWindow, catalog: &Catalog) {
    app.set_favorites_count(catalog.count(&catalog.profile.favorites));
    app.set_hidden_count(
        catalog
            .games
            .iter()
            .filter(|g| catalog.profile.hidden.contains(&g.app_id))
            .count() as i32,
    );
    if app.get_active_section() == Section::Home {
        app.set_home_data(home_data(catalog));
    } else {
        render_library(app, catalog);
    }
    if app.get_details_open() {
        if let Some(game) = catalog.game(app.get_selected_game().app_id as u32) {
            app.set_selected_game(entry(catalog, game));
        } else {
            app.set_details_open(false);
        }
    }
    collections(app, catalog);
}

fn render_library(app: &AppWindow, catalog: &Catalog) {
    let visible = catalog.visible(
        app.get_scope(),
        &app.get_collection_name(),
        app.get_filter(),
        &app.get_search_text(),
    );
    let featured = spotlight(&visible, &catalog.streaks)
        .into_iter()
        .map(|g| entry(catalog, g))
        .collect::<Vec<_>>();
    let selected = app.get_featured_game().app_id;
    // Keep an explicitly browsed slide, but let the first slide follow
    // LastPlayed again after a rescan or a cleared search.
    let position = if app.get_featured_index() == 0 {
        0
    } else {
        featured
            .iter()
            .position(|g| g.app_id == selected)
            .unwrap_or_default()
    };
    app.set_featured_games(ModelRc::new(VecModel::from(featured)));
    app.set_featured_index(position as i32);
    let games = visible
        .into_iter()
        .map(|game| entry(catalog, game))
        .collect::<Vec<_>>();
    // Preserve identity through sorting, filtering, view changes and rescans.
    let old_id = app.get_focused_id();
    let index = if games.is_empty() {
        -1
    } else {
        games.iter().position(|g| g.app_id == old_id).unwrap_or(0) as i32
    };
    app.set_game_entries(ModelRc::new(VecModel::from(games)));
    app.set_game_index(index);
}

fn home_data(catalog: &Catalog) -> HomeData {
    let profile = &catalog.profile;
    let mut blocks = Vec::with_capacity(profile.home.blocks().len());
    let mut visible = Vec::with_capacity(blocks.capacity());
    for &(block, shown) in profile.home.blocks() {
        let kind = match block {
            Block::Recent => HomeKind::Recent,
            Block::Downloads => HomeKind::Downloads,
            Block::Friends => HomeKind::Friends,
            Block::Notes => HomeKind::Notes,
            Block::Collection => HomeKind::Collection,
        };
        blocks.push(HomeBlock { kind, shown });
        if shown {
            visible.push(kind);
        }
    }
    let downloads = if visible.contains(&HomeKind::Downloads) {
        let summary = profile.home_downloads(&catalog.games, catalog.running, &catalog.remaining);
        match (summary.active, summary.waiting) {
            (0, 0) => "Нет активных загрузок и ожидающих обновлений".into(),
            (0, waiting) => format!("Ожидают обновления: {waiting}"),
            (active, waiting) => format!(
                "Активные: {active}   ·   Осталось {}   ·   Ожидают: {waiting}",
                format_size(summary.remaining)
            ),
        }
    } else {
        String::new()
    };
    let preview = profile.home_preview(&catalog.games, &catalog.streaks);
    let games = |items: Vec<&InstalledGame>| {
        ModelRc::new(VecModel::from(
            items
                .into_iter()
                .map(|g| entry(catalog, g))
                .collect::<Vec<_>>(),
        ))
    };
    let notes = preview
        .notes
        .into_iter()
        .map(|(game, text)| HomeNote {
            app_id: game.app_id as i32,
            name: game.name.as_str().into(),
            text: text.into(),
        })
        .collect::<Vec<_>>();
    HomeData {
        blocks: ModelRc::new(VecModel::from(blocks)),
        visible: ModelRc::new(VecModel::from(visible)),
        recent: games(preview.recent),
        downloads: downloads.into(),
        notes: ModelRc::new(VecModel::from(notes)),
        pinned_name: profile.home.pinned.as_deref().unwrap_or_default().into(),
        pinned: games(preview.pinned),
        open_on_start: profile.home.open_on_start,
    }
}
