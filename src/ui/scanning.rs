//! Single, explicitly requested scan. The profile worker only sees games
//! individually approved by the user. All filesystem work stays off the UI thread.
use super::{format_size, lock_games, storage, AppWindow, FoundGame, Section, SharedLibrary};
use ruststeam::scan::{self, Candidate, Progress, Report};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Session {
    cancel: Arc<AtomicBool>,
    revision: Arc<AtomicU64>,
    suggestions: Arc<Mutex<Vec<Candidate>>>,
}

struct Selection {
    root: PathBuf,
    profile: PathBuf,
    known: Vec<PathBuf>,
}

fn selection(app: &AppWindow, library: &SharedLibrary) -> Option<Selection> {
    let group = storage::selected(app).filter(|g| g.drive && g.scannable)?;
    let data = lock_games(library);
    Some(Selection {
        root: PathBuf::from(group.path.as_str()),
        profile: data.profile_file.clone()?,
        known: data
            .profile
            .local_games
            .values()
            .map(|g| PathBuf::from(&g.path))
            .collect(),
    })
}

impl Session {
    fn clear(&self, app: &AppWindow) {
        self.revision.fetch_add(1, Ordering::Relaxed);
        self.suggestions.lock().unwrap().clear();
        app.set_found_games(ModelRc::default());
        app.set_scan_message(Default::default());
    }

    fn display(&self, app: &AppWindow) {
        let rows: Vec<_> = self
            .suggestions
            .lock()
            .unwrap()
            .iter()
            .map(|game| FoundGame {
                name: game.title.as_str().into(),
                evidence: game.evidence.as_str().into(),
                size_text: format_size(game.bytes).into(),
                path: game.path.to_string_lossy().as_ref().into(),
            })
            .collect();
        app.set_found_games(ModelRc::new(VecModel::from(rows)));
    }

    fn restore(&self, app: &AppWindow, library: &SharedLibrary) {
        if app.get_active_section() != Section::Storage
            || (app.get_scanning() && !app.get_stopping_scan())
            || app.get_adding_found()
            || !self.suggestions.lock().unwrap().is_empty()
        {
            return;
        }
        let Some(Selection {
            root,
            profile,
            known,
        }) = selection(app, library)
        else {
            return;
        };
        let revision = self.revision.fetch_add(1, Ordering::Relaxed) + 1;
        let session = self.clone();
        let ui = app.as_weak();
        let started = std::thread::Builder::new()
            .name("restore-scan".into())
            .spawn(move || {
                let pending = scan::cache::load(&profile, &root, &known);
                let _ = ui.upgrade_in_event_loop(move |app| {
                    if revision != session.revision.load(Ordering::Relaxed)
                        || app.get_active_section() != Section::Storage
                        || !storage::selected(&app)
                            .is_some_and(|g| Path::new(g.path.as_str()) == root)
                    {
                        return;
                    }
                    match pending {
                        Ok(games) if !games.is_empty() => {
                            let count = games.len();
                            *session.suggestions.lock().unwrap() = games;
                            session.display(&app);
                            app.set_scan_message(
                                format!("Найдено при прошлом поиске · {count}").into(),
                            );
                        }
                        Ok(_) => {}
                        Err(_) => app.set_scan_message(
                            "Не удалось восстановить результаты. Повторите поиск.".into(),
                        ),
                    }
                });
            });
        if started.is_err() {
            app.set_scan_message("Не удалось открыть результаты предыдущего поиска.".into());
        }
    }

    fn finish(&self, app: &AppWindow, result: io::Result<Report>, saved: bool) {
        app.set_scanning(false);
        app.set_stopping_scan(false);
        if self.cancel.load(Ordering::Relaxed) || app.get_active_section() != Section::Storage {
            return;
        }
        match result {
            Ok(report) => {
                let p = report.progress;
                let message = if !saved {
                    format!(
                        "Найдено {} · Не удалось сохранить результаты поиска",
                        report.games.len()
                    )
                } else if report.games.is_empty() {
                    format!(
                        "Новых игр нет · Папок проверено {} · Пропущено {}",
                        p.directories, p.skipped
                    )
                } else {
                    format!(
                        "Найдено {} · Папок проверено {} · Пропущено {}",
                        report.games.len(),
                        p.directories,
                        p.skipped
                    )
                };
                *self.suggestions.lock().unwrap() = report.games;
                self.display(app);
                app.set_scan_message(message.into());
            }
            Err(_) => app.set_scan_message(
                "Не удалось прочитать диск. Проверьте подключение и доступ.".into(),
            ),
        }
    }

    fn start(&self, app: &AppWindow, library: &SharedLibrary) {
        if app.get_scanning()
            || app.get_adding_found()
            || app.get_active_section() != Section::Storage
        {
            return;
        }
        let Some(Selection {
            root,
            profile,
            known,
        }) = selection(app, library)
        else {
            return;
        };
        self.clear(app);
        self.cancel.store(false, Ordering::Relaxed);
        app.set_scanning(true);
        app.set_scan_message("Поиск установленных игр…".into());
        let session = self.clone();
        let ui = app.as_weak();
        let started = std::thread::Builder::new()
            .name("scan-games".into())
            .spawn(move || {
                #[cfg(not(test))]
                use scan::scan_drive as run;
                #[cfg(test)]
                use scan::scan_local_folder as run;
                #[cfg(test)]
                assert!(root.starts_with(std::env::temp_dir()) && root.parent().is_some());
                let result = run(&root, &known, &session.cancel, |p: Progress| {
                    let cancel = session.cancel.clone();
                    let _ = ui.upgrade_in_event_loop(move |app| {
                        if !cancel.load(Ordering::Relaxed) && app.get_scanning() {
                            app.set_scan_message(
                                format!(
                                    "Папок проверено {} · Найдено {}",
                                    p.directories, p.matches
                                )
                                .into(),
                            );
                        }
                    });
                });
                let saved = result.as_ref().is_ok_and(|report| {
                    !session.cancel.load(Ordering::Relaxed)
                        && scan::cache::save(&profile, &root, &report.games).is_ok()
                });
                let _ = ui.upgrade_in_event_loop(move |app| session.finish(&app, result, saved));
            });
        if let Err(error) = started {
            self.finish(app, Err(error), false);
        }
    }
}

pub(super) fn wire(
    app: &AppWindow,
    library: &SharedLibrary,
    submit: impl Fn(usize, Candidate) -> bool + 'static,
) {
    let session = Session::default();
    let ui = app.as_weak();
    let shared = library.clone();
    app.on_load_drives(move || {
        let Some(app) = ui.upgrade() else { return };
        if app.get_loading_drives() || app.get_scanning() {
            return;
        }
        app.set_loading_drives(true);
        let shared = shared.clone();
        let weak = ui.clone();
        let started = std::thread::Builder::new()
            .name("drives".into())
            .spawn(move || {
                let drives = scan::drives();
                let _ = weak.upgrade_in_event_loop(move |app| {
                    app.set_loading_drives(false);
                    if let Ok(drives) = drives {
                        let mut data = lock_games(&shared);
                        data.drives = drives;
                        storage::populate(&app, &data);
                        drop(data);
                        app.invoke_restore_scan();
                    } else {
                        app.set_scan_message(
                            "Не удалось получить список дисков. Откройте хранилище ещё раз.".into(),
                        );
                    }
                });
            });
        if started.is_err() {
            app.set_loading_drives(false);
            app.set_scan_message("Не удалось запросить список дисков.".into());
        }
    });

    let ui = app.as_weak();
    let current = session.clone();
    let shared = library.clone();
    app.on_restore_scan(move || {
        if let Some(app) = ui.upgrade() {
            current.restore(&app, &shared);
        }
    });

    let ui = app.as_weak();
    let current = session.clone();
    let shared = library.clone();
    app.on_start_scan(move || {
        if let Some(app) = ui.upgrade() {
            current.start(&app, &shared);
        }
    });

    let ui = app.as_weak();
    let current = session.clone();
    app.on_dismiss_scan(move || {
        let Some(app) = ui.upgrade() else { return };
        current.cancel.store(true, Ordering::Relaxed);
        current.clear(&app);
        if app.get_scanning() {
            app.set_stopping_scan(true);
            app.set_scan_message("Поиск отменён".into());
        }
    });

    let ui = app.as_weak();
    let current = session.clone();
    app.on_accept_found(move |index| {
        let Some(app) = ui.upgrade() else { return };
        if app.get_active_section() != Section::Storage
            || !app.get_editable()
            || app.get_scanning()
            || app.get_adding_found()
        {
            return;
        }
        let index = index as usize;
        let game = current.suggestions.lock().unwrap().get(index).cloned();
        if let Some(game) = game {
            app.set_adding_found(true);
            if !submit(index, game) {
                app.set_adding_found(false);
                app.set_scan_message("Не удалось передать игру на проверку.".into());
            }
        }
    });

    let ui = app.as_weak();
    let shared = library.clone();
    app.on_found_saved(move |index, error| {
        let Some(app) = ui.upgrade() else { return };
        app.set_adding_found(false);
        let index = index as usize;
        if error.is_empty() {
            storage::populate(&app, &lock_games(&shared));
            app.set_library_hint(Default::default());
            app.invoke_rebuild();
        }
        let mut items = session.suggestions.lock().unwrap();
        if index >= items.len() {
            drop(items);
            session.restore(&app, &shared);
            return;
        }
        if !error.is_empty() {
            drop(items);
            app.set_scan_message(error);
            return;
        }
        items.remove(index);
        let left = items.len();
        drop(items);
        session.display(&app);
        app.set_scan_message(if left == 0 {
            "Игра добавлена в библиотеку.".into()
        } else {
            format!("Игра добавлена · Осталось проверить {left}").into()
        });
    });
}
