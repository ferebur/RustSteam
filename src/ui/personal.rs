//! Profile edits and library navigation. The UI applies edits immediately,
//! a single writer preserves their order and is drained when the window closes.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use ruststeam::profile::Profile;
use ruststeam::steam::manifest::InstalledGame;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use super::catalog::{last_played, spotlight, toggle, Catalog};
use super::{
    lock_games, path_text, to_game_entry, AppWindow, Art, Collection, Edit, GameEntry, Scope,
    SharedLibrary,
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
            Edit::Create => match profile.create_collection(value.as_str()) {
                Ok(name) => {
                    if id != 0 {
                        if let Some(ids) = profile.collections.get_mut(&name) {
                            ids.insert(id);
                        }
                    } else {
                        app.set_scope(Scope::Collection);
                        app.set_collection_name(name.into());
                        app.set_search_text(Default::default());
                        app.set_filter(super::Filter::All);
                        app.set_active_section(super::Section::Library);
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
                profile.collections.remove(value.as_str());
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
            Edit::Preferences => {
                profile.accent = app.get_accent_index() as u8;
                profile.theme = app.get_palette_index() as u8;
                profile.layout = app.get_layout_mode() as u8;
                profile.sort = app.get_sort_mode() as u8;
                profile.show_hero = app.get_show_hero();
                profile.show_art = app.get_show_art();
            }
            Edit::Reset => {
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

pub(super) fn apply(app: &AppWindow, profile: &Profile) {
    app.set_accent_index(profile.accent.into());
    app.set_palette_index(profile.theme.into());
    app.set_layout_mode(profile.layout.into());
    app.set_sort_mode(profile.sort.into());
    app.set_show_hero(profile.show_hero);
    app.set_show_art(profile.show_art);
}

fn entry(catalog: &Catalog, game: &InstalledGame) -> GameEntry {
    let mut entry = to_game_entry(game, catalog.running, catalog.now);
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
    let visible = catalog.visible(
        app.get_scope(),
        &app.get_collection_name(),
        app.get_filter(),
        &app.get_search_text(),
    );
    let featured = spotlight(&visible)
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
    app.set_game_entries(ModelRc::new(VecModel::from(games)));
    if app.get_details_open() {
        if let Some(game) = catalog.game(app.get_selected_game().app_id as u32) {
            app.set_selected_game(entry(catalog, game));
        } else {
            app.set_details_open(false);
        }
    }
    collections(app, catalog);
}
