//! Profile edits and library navigation. A single worker checks new images
//! and flushes pending edits when the window closes.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use ruststeam::home::Block;
use ruststeam::local::LocalGame;
use ruststeam::profile::{AppearanceChange, Design, Profile, Style, ThemePreset};
use ruststeam::steam::manifest::InstalledGame;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use super::catalog::{last_played, spotlight, toggle, Catalog};
use super::{
    format_size, lock_games, path_text, to_game_entry, AppWindow, Art, Collection, Edit, GameEntry,
    HomeBlock, HomeData, HomeKind, HomeNote, Scope, Section, SharedLibrary,
};

enum WriteRequest {
    Changed,
    Flush(&'static str),
    AddLocal(String),
    AddFound(usize, ruststeam::scan::Candidate),
    LaunchLocal(u32),
    Check(AppearanceChange, Vec<(&'static str, String)>),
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

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// Record success before the writer can receive Finish. Only the wait thread
// retains the child handle; closing RustSteam never stops the game.
fn launch_local(
    shared: &SharedLibrary,
    ui: &slint::Weak<AppWindow>,
    id: u32,
) -> Result<(), String> {
    let local = {
        let catalog = lock_games(shared);
        if catalog.local_running.contains(&id) {
            return Err("Игра уже запущена.".into());
        }
        catalog
            .local(id)
            .cloned()
            .ok_or("Игра больше недоступна.")?
    };
    let mut child = local
        .launch()
        .map_err(|err| format!("Не удалось запустить игру: {err}"))?;
    lock_games(shared).mark_launched(id, now());
    let ui_end = ui.clone();
    let weak = std::sync::Arc::downgrade(shared);
    let monitor = std::thread::Builder::new()
        .name("game-exit".into())
        .spawn(move || {
            let result = child.wait();
            if let Some(shared) = weak.upgrade() {
                lock_games(&shared).mark_local_finished(id, now());
                let _ = ui_end.upgrade_in_event_loop(move |app| {
                    if let Err(error) = result {
                        app.set_status_hint(
                            format!("Не удалось проверить выход из игры: {error}").into(),
                        );
                    }
                    app.invoke_rebuild();
                });
            }
        });
    if monitor.is_err() {
        lock_games(shared).mark_local_finished(id, now());
    }
    let _ = ui.upgrade_in_event_loop(move |app| {
        app.invoke_rebuild();
        if monitor.is_err() {
            app.set_status_hint("Игра запущена. Отслеживание выхода недоступно.".into());
        }
    });
    Ok(())
}

fn import_found(
    shared: &SharedLibrary,
    game: ruststeam::scan::Candidate,
) -> Result<(), &'static str> {
    let path = game
        .verified_path()
        .map_err(|_| "Файл изменён или недоступен. Повторите поиск.")?;
    let mut local = LocalGame::from_file(path)?;
    local.size_on_disk = game.bytes;
    let mut catalog = lock_games(shared);
    if !catalog.editable {
        return Err("Профиль доступен только для чтения.");
    }
    let id = catalog.insert_local(local)?;
    if !game.title.is_empty() && catalog.game(id).is_some_and(|g| g.name != game.title) {
        catalog.profile.designs.entry(id).or_default().title = game.title;
        catalog.apply_titles();
    }
    Ok(())
}

pub(super) fn wire(
    app: &AppWindow,
    library: &SharedLibrary,
    path: std::path::PathBuf,
) -> Result<Writer, slint::PlatformError> {
    wire_theme(app, library, path.clone());
    let (send, receive) = mpsc::channel::<WriteRequest>();
    let source = library.clone();
    let weak = app.as_weak();
    let thread = std::thread::Builder::new()
        .name("profile".into())
        .spawn(move || {
            let mut dirty = false;
            let mut failed = false;
            loop {
                let request = if dirty {
                    match receive.recv_timeout(Duration::from_millis(220)) {
                        Ok(request) => Some(request),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => Some(WriteRequest::Finish),
                    }
                } else {
                    Some(receive.recv().unwrap_or(WriteRequest::Finish))
                };
                let mut confirmation = None;
                let finishing = match request {
                    Some(WriteRequest::Flush(message)) => {
                        confirmation = Some(message);
                        false
                    }
                    Some(WriteRequest::Changed) => {
                        dirty = true;
                        continue;
                    }
                    Some(WriteRequest::AddLocal(path)) => {
                        let result = LocalGame::from_file(path)
                            .and_then(|game| lock_games(&source).insert_local(game));
                        dirty |= result.is_ok();
                        let data = source.clone();
                        let _ = weak.upgrade_in_event_loop(move |app| match result {
                            Ok(id) => {
                                app.set_library_hint(Default::default());
                                super::storage::populate(&app, &lock_games(&data));
                                app.invoke_show_added_game(id as i32);
                            }
                            Err(error) => app.set_status_hint(error.into()),
                        });
                        continue;
                    }
                    Some(WriteRequest::AddFound(index, game)) => {
                        let result = import_found(&source, game);
                        dirty |= result.is_ok();
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            app.invoke_found_saved(index as i32, result.err().unwrap_or_default().into());
                        });
                        continue;
                    }
                    Some(WriteRequest::LaunchLocal(id)) => {
                        match launch_local(&source, &weak, id) {
                            Ok(()) => dirty = true,
                            Err(err) => {
                                let _ = weak.upgrade_in_event_loop(move |app| app.set_status_hint(err.into()));
                            }
                        }
                        continue;
                    }
                    Some(WriteRequest::Check(change, images)) => {
                        let bad = images.iter().find(|(_, file)| !ruststeam::steam::artwork::valid_image(file))
                            .map(|(label, _)| *label);
                        let action = match change {
                            AppearanceChange::Game(..) => Edit::Design,
                            AppearanceChange::Brand { .. } => Edit::Brand,
                            AppearanceChange::Wallpaper(_) => Edit::Wallpaper,
                        };
                        if bad.is_none() {
                            // Commit before handling Finish, even on an immediate close.
                            change.apply(&mut lock_games(&source).profile);
                            dirty = true;
                        }
                        let shared = source.clone();
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            app.set_art_busy(false);
                            if let Some(label) = bad {
                                app.set_status_hint(format!("{label} · нужен доступный локальный PNG или JPEG до 8 МиБ и 4096 px.").into());
                            } else {
                                show_appearance(&app, &mut lock_games(&shared), action);
                            }
                        });
                        continue;
                    }
                    Some(WriteRequest::Finish) if !dirty && !failed => break,
                    Some(WriteRequest::Finish) => true,
                    None => false,
                };
                dirty = false;
                let (profile, mut destination) = {
                    let data = lock_games(&source);
                    (data.profile.clone(), data.profile_file.clone().unwrap_or_else(|| path.clone()))
                };
                let before = destination.clone();
                let alternative = if destination == path {
                    ruststeam::data::profile_alternative(&path)
                } else {
                    None
                };
                let error = ruststeam::data::save_profile(&profile, &mut destination,
                    alternative.as_deref())
                    .err()
                    .map(|err| format!("Не удалось сохранить профиль: {err}"))
                    .unwrap_or_default();
                failed = !error.is_empty();
                if failed {
                    ruststeam::log::log_error(&error);
                }
                let moved = destination != before;
                if moved {
                    lock_games(&source).profile_file = Some(destination.clone());
                }
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if moved {
                        show_location(&app, &destination);
                        app.set_status_hint("Профиль сохранён в резервной папке. Путь указан в настройках.".into());
                    } else if error.is_empty() {
                        if let Some(message) = confirmation {
                            app.set_status_hint(message.into());
                        }
                    } else if app.get_details_open() {
                        app.set_status_hint(error.as_str().into());
                    }
                    app.set_profile_error(error.into())
                });
                if finishing {
                    break;
                }
            }
        })
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;

    let weak = app.as_weak();
    let queue = send.clone();
    super::scanning::wire(app, library, move |index, game| {
        queue.send(WriteRequest::AddFound(index, game)).is_ok()
    });

    let queue = send.clone();
    app.on_add_local(move |path| {
        let Some(app) = weak.upgrade() else { return };
        if app.get_editable()
            && queue
                .send(WriteRequest::AddLocal(path.to_string()))
                .is_err()
        {
            app.set_profile_error("Не удалось добавить игру.".into());
        }
    });

    let queue = send.clone();
    let weak = app.as_weak();
    let shared = library.clone();
    app.on_game_clicked(move |id| {
        let Some(app) = weak.upgrade() else { return };
        let id = id as u32;
        if lock_games(&shared).local(id).is_some() {
            if queue.send(WriteRequest::LaunchLocal(id)).is_err() {
                app.set_status_hint("Не удалось передать запрос на запуск.".into());
            }
            return;
        }
        let ui = app.as_weak();
        super::dispatch(&app, move || {
            ruststeam::steam::launch::launch(id).map_err(|e| e.to_string())?;
            let _ = ui.upgrade_in_event_loop(|app| app.set_launch_checks(15));
            Ok("Запрос на запуск передан Windows.")
        });
    });

    let weak = app.as_weak();
    let retry = send.clone();
    app.on_retry_save(move || {
        if let Some(app) = weak.upgrade() {
            if app.get_editable()
                && retry
                    .send(WriteRequest::Flush("Профиль сохранён."))
                    .is_err()
            {
                app.set_profile_error("Не удалось передать профиль на сохранение.".into());
            }
        }
    });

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
        show_design(&app, &catalog.profile, game.app_id);
        app.set_note_done(catalog.profile.completed_notes.contains(&game.app_id));
        app.set_note_present(catalog.profile.notes.contains_key(&game.app_id));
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
            Edit::Design | Edit::Brand | Edit::Wallpaper => {
                if app.get_art_busy() {
                    return;
                }
                let change = match action {
                    Edit::Design if id == app.get_selected_game().app_id as u32 => {
                        AppearanceChange::Game(
                            id,
                            Design {
                                title: app.get_custom_title().trim().to_owned(),
                                cover: image_path(app.get_custom_cover()),
                                banner: image_path(app.get_custom_banner()),
                                avatar: image_path(app.get_custom_avatar()),
                                logo: image_path(app.get_custom_logo()),
                            },
                        )
                    }
                    Edit::Brand => AppearanceChange::Brand {
                        name: app.get_brand_draft().trim().to_owned(),
                        icon: image_path(app.get_icon_draft()),
                    },
                    Edit::Wallpaper => AppearanceChange::Wallpaper(image_path(value)),
                    _ => return,
                };
                match change.changed_images(profile) {
                    Err(message) => app.set_status_hint(message.into()),
                    Ok(images) if images.is_empty() => {
                        change.apply(profile);
                        show_appearance(&app, &mut catalog, action);
                        if queue.send(WriteRequest::Changed).is_err() {
                            app.set_profile_error(
                                "Не удалось передать профиль на сохранение.".into(),
                            );
                        }
                    }
                    Ok(images) => {
                        if queue.send(WriteRequest::Check(change, images)).is_ok() {
                            app.set_art_busy(true);
                        } else {
                            app.set_profile_error(
                                "Не удалось передать профиль на сохранение.".into(),
                            );
                        }
                    }
                }
                return;
            }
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
            Edit::ToggleNote | Edit::DeleteNote => {
                if !profile.notes.contains_key(&id) {
                    return;
                }
                if action == Edit::ToggleNote {
                    profile.toggle_note(id);
                } else {
                    profile.set_note(id, "");
                }
                if app.get_details_open() && app.get_selected_game().app_id as u32 == id {
                    app.set_note_done(profile.completed_notes.contains(&id));
                    app.set_note_present(profile.notes.contains_key(&id));
                    if action == Edit::DeleteNote {
                        app.set_note_text(Default::default());
                    }
                }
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
                app.set_note_present(profile.notes.contains_key(&id));
                app.set_note_done(profile.completed_notes.contains(&id));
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
                if app.get_art_busy() {
                    return;
                }
                profile.wallpaper.clear();
                profile.brand.clear();
                profile.brand_icon.clear();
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
        // Membership changes are discrete. Persist them without waiting for a
        // pause in typing, and acknowledge only a completed file replacement.
        let request = match action {
            Edit::Favorite => WriteRequest::Flush("Избранное сохранено на этом компьютере."),
            Edit::Member | Edit::Create | Edit::CreatePinned | Edit::Delete => {
                WriteRequest::Flush("Коллекции сохранены на этом компьютере.")
            }
            _ => WriteRequest::Changed,
        };
        if queue.send(request).is_err() {
            app.set_profile_error("Не удалось передать профиль на сохранение.".into());
        }
        if old_art != profile.show_art || action == Edit::Reset {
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

fn image_path(value: slint::SharedString) -> String {
    value.trim().trim_matches('"').to_owned()
}

pub(super) fn show_location(app: &AppWindow, path: &std::path::Path) {
    app.set_profile_location(path_text(Some(path)));
    app.set_theme_location(path_text(Some(&path.with_file_name("theme.txt"))));
}

fn show_design(app: &AppWindow, profile: &Profile, id: u32) {
    let design = profile.designs.get(&id).cloned().unwrap_or_default();
    app.set_custom_title(design.title.into());
    app.set_custom_cover(design.cover.into());
    app.set_custom_banner(design.banner.into());
    app.set_custom_logo(design.logo.into());
    app.set_custom_avatar(design.avatar.into());
}

fn show_brand(app: &AppWindow, profile: &Profile) {
    app.set_brand_name(profile.brand.as_str().into());
    app.set_brand_icon(profile.brand_icon.as_str().into());
    app.set_brand_draft(app.get_brand_name());
    app.set_icon_draft(app.get_brand_icon());
}

fn show_wallpaper(app: &AppWindow, profile: &Profile) {
    app.set_wallpaper_path(profile.wallpaper.as_str().into());
    app.set_wallpaper_draft(app.get_wallpaper_path());
}

fn show_appearance(app: &AppWindow, catalog: &mut Catalog, action: Edit) {
    match action {
        Edit::Design => {
            catalog.apply_titles();
            super::storage::populate(app, catalog);
            show_design(app, &catalog.profile, app.get_selected_game().app_id as u32);
            render(app, catalog);
        }
        Edit::Brand => show_brand(app, &catalog.profile),
        Edit::Wallpaper => show_wallpaper(app, &catalog.profile),
        _ => return,
    }
    reset_art(app, catalog);
    app.set_status_hint(
        if action == Edit::Design && !catalog.profile.show_art {
            "Оформление применено. Показ обложек выключен в настройках."
        } else {
            "Оформление применено."
        }
        .into(),
    );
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
    if !catalog.profile.wallpaper.is_empty() || !catalog.profile.brand_icon.is_empty() {
        reset_art(app, catalog);
    }
    catalog.editable = true;
    app.set_editable(true);
    if app.get_active_section() == Section::Home {
        render(app, catalog);
    }
}

pub(super) fn apply(app: &AppWindow, profile: &Profile) {
    show_wallpaper(app, profile);
    show_brand(app, profile);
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
    app.on_transfer_theme(move |exporting, selected| {
        let Some(app) = weak.upgrade() else { return };
        if !app.get_editable() || app.get_theme_busy() {
            return;
        }
        let (preset, active) = {
            let data = lock_games(&shared);
            (
                data.profile.preset(),
                data.profile_file.clone().unwrap_or_else(|| path.clone()),
            )
        };
        let alternative = if exporting && active == path {
            ruststeam::data::profile_alternative(&path)
        } else {
            None
        };
        let path = if exporting {
            active.with_file_name("theme.txt")
        } else {
            if selected.is_empty() {
                return;
            }
            std::path::PathBuf::from(selected.as_str())
        };
        let weak = app.as_weak();
        app.set_theme_busy(true);
        app.set_theme_message("Работа с файлом…".into());
        let task = std::thread::Builder::new()
            .name("theme".into())
            .spawn(move || {
                let transfer = |file: &std::path::Path| {
                    if exporting {
                        preset.export(file).map(|()| None)
                    } else {
                        ThemePreset::import(file).map(Some)
                    }
                };
                let mut file = path;
                let mut result = transfer(&file);
                if let (Some(alt), Err(e)) = (alternative, &result) {
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        file = alt.join("theme.txt");
                        result = transfer(&file);
                    }
                }
                let _ = weak.upgrade_in_event_loop(move |app| {
                    app.set_theme_busy(false);
                    if result.is_ok() {
                        app.set_theme_location(path_text(Some(&file)));
                    }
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
                            "Выбранный файл темы не найден."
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
    if let Some(local) = catalog.local(game.app_id) {
        entry.local_path = local.path.as_str().into();
        entry.status = if catalog.local_running.contains(&game.app_id) {
            super::GameStatus::Running
        } else {
            super::GameStatus::Installed
        };
        if local.size_on_disk == 0 {
            entry.size_text = "Вне Steam".into();
        }
    }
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
            done: profile.completed_notes.contains(&game.app_id),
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
