//! Slint bridge for a cached, low-frequency Steam News worker.
use super::{
    initials, lock_games, personal, settings_file_path, AppWindow, GameEntry, NewsRow,
    SharedLibrary,
};
use ruststeam::steam::news::{self, Snapshot};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::sync::Arc;

fn display(app: &AppWindow, library: &SharedLibrary, snapshot: Snapshot, count: usize, done: bool) {
    let catalog = lock_games(library);
    let mut rows = Vec::new();
    for (id, item, checked) in snapshot.rows {
        let Some(game) = catalog.game(id) else {
            continue;
        };
        if catalog.profile.hidden.contains(&id) || game.install_dir.is_empty() {
            continue;
        }
        rows.push(NewsRow {
            game: GameEntry {
                app_id: id as i32,
                name: game.name.as_str().into(),
                initials: initials(&game.name),
                ..Default::default()
            },
            headline: item.title.into(),
            date: item
                .date
                .map_or_else(|| "Дата не объявлена".to_owned(), |d| d.to_string())
                .into(),
            article: item.article.to_string().into(),
            details: format!(
                "Опубликовано {} · Проверено {}",
                news::checked_at(item.published),
                news::checked_at(checked)
            )
            .into(),
        });
    }
    drop(catalog);
    app.set_upcoming(ModelRc::new(VecModel::from(rows)));
    if done {
        let when = snapshot
            .last_check
            .map(news::checked_at)
            .unwrap_or_default();
        let hint = if snapshot.cache_error {
            "Не удалось сохранить кэш".to_owned()
        } else if snapshot.failed == count {
            if when.is_empty() {
                "Не удалось связаться со Steam".to_owned()
            } else {
                format!("Кэш от {when}")
            }
        } else if snapshot.failed > 0 {
            format!("Проверено {}/{} · {when}", count - snapshot.failed, count)
        } else {
            format!("Проверено {when}")
        };
        app.set_news_hint(hint.into());
        app.set_news_unavailable(snapshot.failed == count);
        app.set_news_delay(snapshot.next_check_secs as i32);
        app.set_news_busy(false);
        // A different Steam library may have been selected during I/O.
        app.invoke_news_requested(false);
    }
}

pub(super) fn wire(app: &AppWindow, library: &SharedLibrary) {
    let weak = app.as_weak();
    let previous = RefCell::new(Vec::new());
    let library = Arc::clone(library);
    app.on_news_requested(move |manual| {
        let Some(app) = weak.upgrade() else { return };
        if app.get_news_busy() {
            return;
        }
        // The catalog already contains verified Steam manifests and local
        // shortcuts. Only Steam entries have a manifest installation folder.
        let catalog = lock_games(&library);
        let mut ids: Vec<_> = catalog
            .games
            .iter()
            .filter(|g| {
                g.app_id > 0
                    // Steamworks Common Redistributables is a runtime, not a game.
                    && g.app_id != 228_980
                    && !g.install_dir.is_empty()
                    && !catalog.profile.hidden.contains(&g.app_id)
            })
            .map(|g| g.app_id)
            .collect();
        drop(catalog);
        ids.sort_unstable();
        ids.dedup();
        let count = ids.len();
        if *previous.borrow() == ids {
            if !manual && app.get_news_delay() > 0 {
                return;
            }
        } else {
            previous.replace(ids.clone());
            app.set_upcoming(ModelRc::default());
        }
        if ids.is_empty() {
            app.set_news_delay(0);
            app.set_news_unavailable(false);
            app.set_news_hint("Нет установленных игр Steam".into());
            return;
        }
        app.set_news_busy(true);
        let weak = app.as_weak();
        let library = Arc::clone(&library);
        if std::thread::Builder::new()
            .name("steam-news".into())
            .spawn(move || {
                let path = settings_file_path().with_file_name("upcoming-news.tsv");
                let snapshot = news::check(&path, &ids, personal::now(), manual, |cached| {
                    let library = Arc::clone(&library);
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        display(&app, &library, cached, count, false)
                    });
                });
                let _ = weak.upgrade_in_event_loop(move |app| {
                    display(&app, &library, snapshot, count, true)
                });
            })
            .is_err()
        {
            app.set_news_hint("Не удалось начать проверку".into());
            app.set_news_unavailable(true);
            app.set_news_delay(1800);
            app.set_news_busy(false);
        }
    });

    let weak = app.as_weak();
    app.on_open_news(move |id, article| {
        let Ok(number) = article.parse::<u64>() else {
            return;
        };
        let target = weak.clone();
        if std::thread::Builder::new()
            .name("news-link".into())
            .spawn(move || {
                if news::open_announcement(id as u32, number).is_err() {
                    let _ = target.upgrade_in_event_loop(|app| {
                        app.set_news_hint("Не удалось открыть ссылку".into())
                    });
                }
            })
            .is_err()
        {
            if let Some(app) = weak.upgrade() {
                app.set_news_hint("Не удалось открыть ссылку".into());
            }
        }
    });
}
