//! Projection of an installed library into a user's current view.

use std::collections::BTreeSet;
use std::path::PathBuf;

use ruststeam::profile::Profile;
use ruststeam::steam::manifest::InstalledGame;
use ruststeam::steam::status::{game_status, GameStatus};

use super::{Filter, Scope};

#[derive(Default)]
pub(super) struct Catalog {
    pub games: Vec<InstalledGame>,
    pub running: Option<u32>,
    pub now: u64,
    pub root: Option<PathBuf>,
    pub profile: Profile,
    pub editable: bool,
}

impl Catalog {
    pub fn game(&self, id: u32) -> Option<&InstalledGame> {
        self.games.iter().find(|game| game.app_id == id)
    }

    pub fn visible(
        &self,
        scope: Scope,
        collection: &str,
        filter: Filter,
        query: &str,
    ) -> Vec<&InstalledGame> {
        let query = query.trim().to_lowercase();
        let collection = self.profile.collections.get(collection);
        let mut visible: Vec<_> = self
            .games
            .iter()
            .filter(|game| {
                let id = &game.app_id;
                let hidden = self.profile.hidden.contains(id);
                if hidden != (scope == Scope::Hidden) {
                    return false;
                }
                match scope {
                    Scope::Favorites if !self.profile.favorites.contains(id) => return false,
                    Scope::Collection if !collection.is_some_and(|ids| ids.contains(id)) => {
                        return false
                    }
                    _ => {}
                }
                match filter {
                    Filter::Played if game.last_played.unwrap_or_default() == 0 => return false,
                    Filter::Updates
                        if game_status(
                            *id,
                            game.state_flags,
                            game.last_updated,
                            self.running,
                            self.now,
                        ) != GameStatus::NeedsUpdate =>
                    {
                        return false
                    }
                    _ => {}
                }
                true
            })
            .collect();

        if !query.is_empty() {
            // Search the active scope first. Try the other keyboard layout
            // only if the literal title search has no matches.
            let mut found = visible
                .iter()
                .copied()
                .filter(|g| matches_query(&g.name, &query))
                .collect::<Vec<_>>();
            if found.is_empty() {
                if let Some(alternate) = other_layout(&query) {
                    found.extend(
                        visible
                            .iter()
                            .copied()
                            .filter(|g| matches_query(&g.name, &alternate)),
                    );
                }
            }
            visible = found;
        }

        // The scanner already returns alphabetical order. Keep it for ties.
        match self.profile.sort {
            1 => {
                visible.sort_by_key(|game| std::cmp::Reverse(game.last_played.unwrap_or_default()))
            }
            2 => visible.sort_by_key(|game| std::cmp::Reverse(game.size_on_disk)),
            3 => visible.sort_by_key(|game| std::cmp::Reverse(game.last_updated)),
            _ => {}
        }
        visible
    }

    pub fn count(&self, ids: &BTreeSet<u32>) -> i32 {
        self.games
            .iter()
            .filter(|g| ids.contains(&g.app_id) && !self.profile.hidden.contains(&g.app_id))
            .count() as i32
    }
}

pub(super) fn matches_query(title: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let title = title.to_lowercase();
    query.split_whitespace().all(|word| title.contains(word))
}

fn other_layout(query: &str) -> Option<String> {
    const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    if query.chars().filter(|c| c.is_alphabetic()).take(2).count() < 2 {
        return None;
    }
    let translated = query
        .chars()
        .map(|ch| {
            LATIN
                .chars()
                .zip(RUSSIAN.chars())
                .find_map(|(latin, russian)| {
                    if ch == latin {
                        Some(russian)
                    } else if ch == russian {
                        Some(latin)
                    } else {
                        None
                    }
                })
                .unwrap_or(ch)
        })
        .collect::<String>();
    (translated != query).then_some(translated)
}

pub(super) fn toggle(ids: &mut BTreeSet<u32>, id: u32) {
    if !ids.remove(&id) {
        ids.insert(id);
    }
}

pub(super) fn last_played(timestamp: Option<u64>, now: u64) -> String {
    let Some(time) = timestamp.filter(|&value| value > 0) else {
        return "Нет истории запусков".into();
    };
    let elapsed = now.saturating_sub(time);
    match elapsed {
        0..60 => "Только что".into(),
        60..3600 => format!("{} мин назад", elapsed / 60),
        3600..86400 => format!("{} ч назад", elapsed / 3600),
        _ => format!("{} дн. назад", elapsed / 86400),
    }
}

/// Limit spotlight candidates to the five latest launches. Without history
/// the first games in the current view are still available for quick launch.
pub(super) fn spotlight<'a>(visible: &[&'a InstalledGame]) -> Vec<&'a InstalledGame> {
    let mut recent: Vec<_> = visible
        .iter()
        .copied()
        .filter(|game| game.last_played.unwrap_or_default() > 0)
        .collect();
    if recent.is_empty() {
        recent.extend(visible.iter().take(5).copied());
    } else {
        recent.sort_by_key(|game| std::cmp::Reverse(game.last_played));
        recent.truncate(5);
    }
    recent
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog() -> Catalog {
        let games = ["Альфа 2", "Бета", "Гамма", "Дельта"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| InstalledGame {
                app_id: i as u32 + 1,
                name: name.into(),
                install_dir: name.into(),
                size_on_disk: [11, 22, 44, 33][i],
                last_played: [None, Some(99), Some(0), Some(55)][i],
                library: PathBuf::from("C:\\Steam"),
                bytes_to_download: 0,
                state_flags: [4, 6, 6, 4][i],
                last_updated: [99, 88, 77, 66][i],
            })
            .collect();
        Catalog {
            games,
            running: Some(3),
            ..Default::default()
        }
    }

    fn ids(games: Vec<&InstalledGame>) -> Vec<u32> {
        games.iter().map(|g| g.app_id).collect()
    }

    #[test]
    fn hidden_games_are_recoverable_and_excluded_from_all_other_scopes() {
        let mut c = catalog();
        c.profile.favorites.extend([1, 3, 5]);
        c.profile.collections.insert("Тест".into(), [1, 3].into());
        toggle(&mut c.profile.hidden, 1);
        assert_eq!(ids(c.visible(Scope::All, "", Filter::All, "")), [2, 3, 4]);
        assert_eq!(ids(c.visible(Scope::Hidden, "", Filter::All, "")), [1]);
        assert_eq!(ids(c.visible(Scope::Favorites, "", Filter::All, "")), [3]);
        assert_eq!(
            ids(c.visible(Scope::Collection, "Тест", Filter::All, "")),
            [3]
        );
        assert_eq!(c.count(&c.profile.favorites), 1);
        toggle(&mut c.profile.hidden, 1);
        assert_eq!(
            ids(c.visible(Scope::All, "", Filter::All, " 2 АЛЬФА ")),
            [1]
        );
    }

    #[test]
    fn mistyped_layout_is_a_fallback_within_the_current_scope() {
        let mut c = catalog();
        c.games[1].name = "Dota 2".into();
        assert_eq!(ids(c.visible(Scope::All, "", Filter::All, "ВЩЕФ 2")), [2]);
        assert_eq!(ids(c.visible(Scope::All, "", Filter::All, "fkmaf")), [1]);
        assert!(c
            .visible(Scope::Favorites, "", Filter::All, "вщеф")
            .is_empty());
        c.games[0].name = "Вщеф".into();
        assert_eq!(ids(c.visible(Scope::All, "", Filter::All, "вщеф")), [1]);
    }

    #[test]
    fn filters_and_stable_sorts_use_manifest_data() {
        let mut c = catalog();
        assert_eq!(ids(c.visible(Scope::All, "", Filter::Updates, "")), [2]);
        assert_eq!(ids(c.visible(Scope::All, "", Filter::Played, "")), [2, 4]);
        for (sort, order) in [
            (0, [1, 2, 3, 4]),
            (1, [2, 4, 1, 3]),
            (2, [3, 4, 2, 1]),
            (3, [1, 2, 3, 4]),
        ] {
            c.profile.sort = sort;
            assert_eq!(ids(c.visible(Scope::All, "", Filter::All, "")), order);
        }
        let visible = c.visible(Scope::All, "", Filter::All, "");
        assert_eq!(ids(spotlight(&visible)), [2, 4]);
        assert!(spotlight(&[]).is_empty());
        assert_eq!(ids(spotlight(&visible[..1])), [1]);
    }

    #[test]
    fn elapsed_time_is_safe_for_unknown_and_future_timestamps() {
        assert_eq!(last_played(Some(0), 123), last_played(None, 123));
        assert_eq!(last_played(Some(1000), 100), "Только что");
        assert_eq!(last_played(Some(100), 7300), "2 ч назад");
    }
}
