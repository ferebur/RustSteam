//! Single, explicitly requested scan. The profile worker only sees games
//! individually approved by the user. All filesystem work stays off the UI thread.
use super::{format_size, lock_games, storage, AppWindow, FoundGame, Section, SharedLibrary};
use ruststeam::scan::{self, Candidate, Progress, Report};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Session {
    cancel: Arc<AtomicBool>,
    suggestions: Arc<Mutex<Vec<Candidate>>>,
}

impl Session {
    fn clear(&self, app: &AppWindow) {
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
                evidence: game.evidence.into(),
                size_text: format_size(game.bytes).into(),
                path: game.path.to_string_lossy().as_ref().into(),
            })
            .collect();
        app.set_found_games(ModelRc::new(VecModel::from(rows)));
    }

    fn finish(&self, app: &AppWindow, result: io::Result<Report>) {
        app.set_scanning(false);
        app.set_stopping_scan(false);
        if self.cancel.load(Ordering::Relaxed) || app.get_active_section() != Section::Storage {
            return;
        }
        match result {
            Ok(report) => {
                let p = report.progress;
                let message = if report.games.is_empty() {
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
        let Some(group) = storage::selected(app).filter(|g| g.drive && g.scannable) else {
            return;
        };
        let root = PathBuf::from(group.path.as_str());
        let known: Vec<_> = lock_games(library)
            .profile
            .local_games
            .values()
            .map(|g| PathBuf::from(&g.path))
            .collect();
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
                let _ = ui.upgrade_in_event_loop(move |app| session.finish(&app, result));
            });
        if let Err(error) = started {
            self.finish(app, Err(error));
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
