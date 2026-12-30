//! Projection of an installed library into a user's current view.

use ruststeam::search::{matches_query, other_layout};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ruststeam::local::LocalGame;
use ruststeam::profile::Profile;
use ruststeam::steam::exit::GameProcess;
use ruststeam::steam::manifest::InstalledGame;
use ruststeam::steam::status::{game_status, GameStatus};

use super::{Filter, Scope};
use ruststeam::streaks::Streaks;

#[derive(Default)]
pub(super) struct Catalog {
    pub games: Vec<InstalledGame>,
    pub drives: Vec<ruststeam::scan::Drive>,
    pub original_titles: BTreeMap<u32, String>,
    pub remaining: BTreeMap<u32, u64>,
    pub running: Option<u32>,
    pub local_running: BTreeMap<u32, GameProcess>,
    pub now: u64,
    pub streaks: Streaks,
    pub root: Option<PathBuf>,
    pub profile: Profile,
    pub profile_file: Option<PathBuf>,
    pub editable: bool,
}

impl Catalog {
    pub fn replace_scan(&mut self, games: Vec<InstalledGame>) {
        self.games = games;
        self.original_titles.clear();
        if !self.profile.direct_games.is_empty() {
            for game in &mut self.games {
                if let Some(exe) = self.profile.direct_games.get(&game.app_id) {
                    if exe.last_played != 0 {
                        game.last_played = game.last_played.max(Some(exe.last_played));
                    }
                }
            }
        }
        let installed: BTreeSet<_> = if self.profile.local_games.is_empty() {
            BTreeSet::new()
        } else {
            self.games.iter().map(|game| game.app_id).collect()
        };
        for (&id, local) in &self.profile.local_games {
            // Never create two clickable rows with the same dispatch key.
            if !installed.contains(&id) {
                self.games.push(local.entry(id));
            }
        }
        if !self.profile.designs.is_empty() || !self.profile.local_games.is_empty() {
            self.apply_titles();
        }
    }

    pub fn local(&self, id: u32) -> Option<&LocalGame> {
        self.profile.local_games.get(&id).filter(|_| {
            self.game(id)
                .is_some_and(|game| game.install_dir.is_empty() && game.state_flags == 0)
        })
    }

    pub fn set_direct(&mut self, id: u32, exe: Option<LocalGame>) -> Result<(), &'static str> {
        if !self.editable {
            return Err("Профиль недоступен для записи.");
        }
        if id == 0 || self.game(id).is_none() || self.profile.local_games.contains_key(&id) {
            return Err("Выберите установленную игру Steam.");
        }
        if let Some(mut exe) = exe {
            if let Some(previous) = self.profile.direct_games.get(&id) {
                exe.last_played = previous.last_played;
            }
            self.profile.direct_games.insert(id, exe);
        } else {
            self.profile.direct_games.remove(&id);
        }
        Ok(())
    }

    /// None delegates to Steam. A stale UI row must never trigger a launch.
    pub fn launch_target(&self, id: u32) -> Result<Option<&LocalGame>, &'static str> {
        let game = self.game(id).ok_or("Игра больше недоступна.")?;
        if self.local_running.contains_key(&id) || self.running == Some(id) {
            return Err("Игра уже запущена.");
        }
        Ok(self.local(id).or_else(|| self.profile.direct_target(game)))
    }

    pub fn close_target(&self, id: u32) -> Result<GameProcess, &'static str> {
        let game = self.game(id).ok_or("Игра больше недоступна.")?;
        if let Some(process) = self.local_running.get(&id) {
            if self.profile.local_games.contains_key(&id) && self.local(id).is_none() {
                return Err("Состав библиотеки изменился. Обновите список игр.");
            }
            return Ok(process.clone());
        }
        GameProcess::steam(game, self.running)
    }

    pub fn insert_local(&mut self, local: LocalGame) -> Result<u32, &'static str> {
        let id = self.profile.add_local(local, &self.games)?;
        self.games.push(self.profile.local_games[&id].entry(id));
        self.apply_titles();
        Ok(id)
    }

    pub fn mark_launched(&mut self, id: u32, time: u64, pid: u32) {
        if let Some(local) = self
            .profile
            .local_games
            .get_mut(&id)
            .or_else(|| self.profile.direct_games.get_mut(&id))
        {
            local.last_played = time;
            self.local_running
                .insert(id, GameProcess::local(pid, &local.path));
            self.now = time;
            if let Some(game) = self.games.iter_mut().find(|game| game.app_id == id) {
                game.last_played = Some(time);
            }
        }
    }

    pub fn mark_local_finished(&mut self, id: u32, time: u64) {
        self.local_running.remove(&id);
        self.now = time;
    }

    pub fn apply_titles(&mut self) {
        for game in &mut self.games {
            if let Some(original) = self.original_titles.remove(&game.app_id) {
                game.name = original;
            }
            if let Some(d) = self
                .profile
                .designs
                .get(&game.app_id)
                .filter(|d| !d.title.is_empty())
            {
                self.original_titles.insert(
                    game.app_id,
                    std::mem::replace(&mut game.name, d.title.clone()),
                );
            }
        }
        self.games.sort_by_cached_key(|g| g.name.to_lowercase());
    }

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
        if !self.streaks.is_empty() {
            visible.sort_by_key(|g| std::cmp::Reverse(self.streaks.get(&g.app_id).copied()));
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
pub(super) fn spotlight<'a>(
    visible: &[&'a InstalledGame],
    streaks: &Streaks,
) -> Vec<&'a InstalledGame> {
    let mut recent = ruststeam::home::recent_games(visible.iter().copied(), streaks);
    if recent.is_empty() {
        recent.extend(visible.iter().take(5).copied());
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
    fn explicit_direct_launch_is_scoped_to_one_installed_game_and_resettable() {
        let mut c = catalog();
        c.editable = true;
        let exe = ruststeam::local::LocalGame {
            size_on_disk: 0,
            path: r"D:\Games\One.exe".into(),
            last_played: 0,
        };
        assert_eq!(c.launch_target(1), Ok(None));
        assert!(c.set_direct(99, Some(exe.clone())).is_err());
        c.set_direct(1, Some(exe.clone())).unwrap();
        assert_eq!(c.launch_target(1), Ok(Some(&exe)));
        assert_eq!(c.launch_target(2), Ok(None));
        assert!(c.local(1).is_none());
        c.mark_launched(1, 200, 123);
        assert!(c.launch_target(1).is_err());
        assert_eq!(c.close_target(1), Ok(GameProcess::local(123, &exe.path)));
        assert!(c.close_target(2).is_err());
        c.mark_local_finished(1, 300);
        assert!(c.close_target(1).is_err());
        let steam = catalog().games;
        c.replace_scan(steam.clone());
        assert_eq!(c.game(1).unwrap().last_played, Some(200));
        assert_eq!(c.games.len(), steam.len());
        c.set_direct(1, None).unwrap();
        assert_eq!(c.launch_target(1), Ok(None));
        assert!(c.profile.direct_games.is_empty());
    }

    #[test]
    fn pending_updates_and_unknown_states_require_steam_even_with_a_selected_exe() {
        let mut c = catalog();
        c.editable = true;
        let exe = ruststeam::local::LocalGame {
            size_on_disk: 0,
            path: r"D:\Games\One.exe".into(),
            last_played: 0,
        };
        c.set_direct(1, Some(exe)).unwrap();
        for state in [0, 6, 4 | 256, 4 | 512, 4 | 1024, u32::MAX] {
            c.games[0].state_flags = state;
            assert_eq!(c.launch_target(1), Ok(None));
        }
        c.replace_scan(Vec::new());
        assert!(c.launch_target(1).is_err());
    }

    #[test]
    fn finishing_local_game_refreshes_relative_time_without_changing_launch_time() {
        let mut c = catalog();
        let id = c
            .insert_local(ruststeam::local::LocalGame {
                path: r"D:\Apps\Puzzle.exe".into(),
                size_on_disk: 0,
                last_played: 0,
            })
            .unwrap();
        c.mark_launched(id, 1000, 456);
        assert_eq!(
            c.close_target(id),
            Ok(GameProcess::local(456, r"D:\Apps\Puzzle.exe"))
        );
        c.mark_local_finished(id, 4600);
        assert!(c.close_target(id).is_err());
        assert_eq!(c.local(id).unwrap().last_played, 1000);
        assert_eq!(
            last_played(c.game(id).unwrap().last_played, c.now),
            "1 ч назад"
        );
    }

    #[test]
    fn local_game_survives_rescans_and_never_replaces_a_steam_target() {
        let mut c = catalog();
        let steam = c.games.clone();
        let id = c
            .insert_local(ruststeam::local::LocalGame {
                path: r"D:\Apps\Puzzle.exe".into(),
                size_on_disk: 0,
                last_played: 0,
            })
            .unwrap();
        c.mark_launched(id, 1000, 789);
        c.replace_scan(steam);
        assert_eq!(c.game(id).unwrap().last_played, Some(1000));
        assert_eq!(c.local(id).unwrap().last_played, 1000);
        assert_eq!(c.visible(Scope::All, "", Filter::Played, "puzzle").len(), 1);
        let mut collision = c.games[0].clone();
        collision.app_id = id;
        collision.install_dir = "SteamGame".into();
        collision.state_flags = 4;
        c.replace_scan(vec![collision]);
        assert_eq!(c.games.len(), 1);
        assert!(c.local(id).is_none());
        assert!(c.close_target(id).is_err());
        c.replace_scan(vec![]);
        assert!(c.local(id).is_some());
    }

    #[test]
    fn streaks_lead_even_without_timestamps_and_respect_visibility() {
        let mut c = catalog();
        c.streaks.extend([(1, 7), (3, 30), (4, 5)]);
        c.profile.hidden.insert(3);
        c.profile.sort = 1;
        let visible = c.visible(Scope::All, "", Filter::All, "");
        assert_eq!(ids(spotlight(&visible, &c.streaks)), [1, 4, 2]);
        assert_eq!(ids(visible), [1, 4, 2]);
        assert_eq!(ids(c.visible(Scope::All, "", Filter::All, "Бета")), [2]);
        assert_eq!(
            ids(c.profile.home_preview(&c.games, &c.streaks).recent),
            [1, 4, 2]
        );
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
        assert_eq!(ids(spotlight(&visible, &c.streaks)), [2, 4]);
        assert!(spotlight(&[], &c.streaks).is_empty());
        assert_eq!(ids(spotlight(&visible[..1], &c.streaks)), [1]);
    }

    #[test]
    fn elapsed_time_is_safe_for_unknown_and_future_timestamps() {
        assert_eq!(last_played(Some(0), 123), last_played(None, 123));
        assert_eq!(last_played(Some(1000), 100), "Только что");
        assert_eq!(last_played(Some(100), 7300), "2 ч назад");
    }
}
