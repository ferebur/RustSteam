//! Home layout and bounded previews, independent of the current library filters.

use crate::profile::Profile;
use crate::steam::manifest::InstalledGame;
use crate::steam::status::waiting_for_update;
use crate::streaks::Streaks;
use std::collections::BTreeMap;

/// Stable identities for the sections that can be reordered on the home page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    Recent,
    Downloads,
    Friends,
    Notes,
    Collection,
}

impl Block {
    const ALL: [Self; 5] = [
        Self::Recent,
        Self::Downloads,
        Self::Friends,
        Self::Notes,
        Self::Collection,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Downloads => "downloads",
            Self::Friends => "friends",
            Self::Notes => "notes",
            Self::Collection => "collection",
        }
    }
}

/// Hiding a block preserves its position and any pinned collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeLayout {
    blocks: [(Block, bool); Block::ALL.len()],
    pub pinned: Option<String>,
    /// Existing profiles keep the library as the initial view.
    pub open_on_start: bool,
}

impl Default for HomeLayout {
    fn default() -> Self {
        Self {
            blocks: Block::ALL.map(|block| (block, true)),
            pinned: None,
            open_on_start: false,
        }
    }
}

impl HomeLayout {
    /// Blocks and their visibility in the user's chosen order.
    pub fn blocks(&self) -> &[(Block, bool)] {
        &self.blocks
    }

    /// Filter before layout. Keep each original slot so editing a row still
    /// targets the right block even when the Friends feature is disabled.
    pub fn editor_rows(&self, friends: bool) -> impl Iterator<Item = (usize, Block, bool)> + '_ {
        self.blocks
            .iter()
            .enumerate()
            .filter(move |(_, (kind, _))| friends || *kind != Block::Friends)
            .map(|(slot, &(kind, shown))| (slot, kind, shown))
    }

    pub fn move_editor_row(&mut self, row: usize, delta: isize, friends: bool) {
        let Some(other) = row.checked_add_signed(delta) else {
            return;
        };
        let slot = |i| self.editor_rows(friends).nth(i).map(|(slot, _, _)| slot);
        if let (Some(a), Some(b)) = (slot(row), slot(other)) {
            self.blocks.swap(a, b);
        }
    }

    /// Toggle a block in the editor, ignoring stale or invalid row indices.
    pub fn toggle(&mut self, index: usize) {
        if let Some((_, shown)) = self.blocks.get_mut(index) {
            *shown = !*shown;
        }
    }

    /// Move a row by the requested offset without wrapping at the ends.
    pub fn move_by(&mut self, index: usize, delta: isize) {
        if let Some(other) = index.checked_add_signed(delta) {
            if index < self.blocks.len() && other < self.blocks.len() {
                self.blocks.swap(index, other);
            }
        }
    }

    /// Parse the startup preference, each block exactly once, then the pin.
    pub(crate) fn parse(data: &str) -> Option<Self> {
        let mut fields = data.split('\t');
        let mut layout = Self {
            open_on_start: fields.next()?.parse().ok()?,
            ..Self::default()
        };
        for i in 0..layout.blocks.len() {
            let token = fields.next()?;
            let key = token.strip_prefix('-').unwrap_or(token);
            let block = Block::ALL.into_iter().find(|block| block.key() == key)?;
            if layout.blocks[..i].iter().any(|&(b, _)| b == block) {
                return None;
            }
            layout.blocks[i] = (block, token == key);
        }
        let pin = fields.next()?;
        layout.pinned = (!pin.is_empty()).then(|| pin.to_owned());
        fields.next().is_none().then_some(layout)
    }
}

/// Prioritize active streaks, then the most recent launches. Input order breaks timestamp ties.
pub fn recent_games<'a>(
    games: impl IntoIterator<Item = &'a InstalledGame>,
    streaks: &Streaks,
) -> Vec<&'a InstalledGame> {
    const LIMIT: usize = 5;
    let mut recent: Vec<&InstalledGame> = Vec::with_capacity(LIMIT);
    let rank = |game: &InstalledGame| {
        (
            streaks.get(&game.app_id).copied().unwrap_or_default(),
            game.last_played.unwrap_or_default(),
        )
    };
    for game in games {
        let key = rank(game);
        if key == (0, 0) {
            continue;
        }
        let position = recent.partition_point(|other| rank(other) >= key);
        if position < LIMIT {
            if recent.len() == LIMIT {
                recent.pop();
            }
            recent.insert(position, game);
        }
    }
    recent
}

/// Only installed, non-hidden games can appear in the home previews.
#[derive(Debug, Default)]
pub struct Preview<'a> {
    pub recent: Vec<&'a InstalledGame>,
    pub notes: Vec<(&'a InstalledGame, &'a str)>,
    pub pinned: Vec<&'a InstalledGame>,
}

/// Download totals for non-hidden games at the last library refresh.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DownloadSummary {
    pub active: usize,
    pub waiting: usize,
    pub remaining: u64,
}

impl Profile {
    /// Keep the full Downloads page independent of the home visibility rules.
    pub fn home_downloads(
        &self,
        games: &[InstalledGame],
        running: Option<u32>,
        remaining: &BTreeMap<u32, u64>,
    ) -> DownloadSummary {
        let mut summary = DownloadSummary::default();
        for (&id, &bytes) in remaining {
            if !self.hidden.contains(&id) {
                summary.active += 1;
                summary.remaining = summary.remaining.saturating_add(bytes);
            }
        }
        summary.waiting = games
            .iter()
            .filter(|g| waiting_for_update(g.app_id, g.state_flags, running))
            .filter(|g| !self.hidden.contains(&g.app_id) && !remaining.contains_key(&g.app_id))
            .count();
        summary
    }

    /// Build small previews without copying game metadata or entire notes.
    pub fn home_preview<'a>(
        &'a self,
        games: &'a [InstalledGame],
        streaks: &Streaks,
    ) -> Preview<'a> {
        let mut preview = Preview::default();
        let visible = games.iter().filter(|g| !self.hidden.contains(&g.app_id));
        for &(block, shown) in self.home.blocks() {
            if !shown {
                continue;
            }
            match block {
                Block::Recent => preview.recent = recent_games(visible.clone(), streaks),
                Block::Notes if !self.notes.is_empty() => {
                    preview.notes = visible
                        .clone()
                        .filter_map(|g| {
                            let note = self.notes.get(&g.app_id)?.trim_start();
                            let end = note.char_indices().nth(120).map_or(note.len(), |(i, _)| i);
                            Some((g, note[..end].lines().next()?))
                        })
                        .take(3)
                        .collect();
                }
                Block::Collection => {
                    if let Some(ids) = self
                        .home
                        .pinned
                        .as_ref()
                        .and_then(|n| self.collections.get(n))
                    {
                        preview.pinned = visible
                            .clone()
                            .filter(|g| ids.contains(&g.app_id))
                            .take(3)
                            .collect();
                    }
                }
                _ => {}
            }
        }
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: u32) -> InstalledGame {
        InstalledGame {
            app_id: id,
            name: format!("Game {id}"),
            install_dir: String::new(),
            size_on_disk: 0,
            last_played: Some(id.into()),
            library: Default::default(),
            bytes_to_download: 0,
            state_flags: 4,
            last_updated: 0,
        }
    }

    #[test]
    fn download_summary_excludes_hidden_and_running_updates() {
        let mut games: Vec<_> = (1..=4).map(game).collect();
        for game in &mut games {
            game.state_flags = 6;
        }
        let mut profile = Profile::default();
        profile.hidden.extend([2, 5]);
        let jobs = [(4, 125), (5, 800), (6, 250)].into();
        let summary = profile.home_downloads(&games, Some(1), &jobs);
        assert_eq!(summary.active, 2);
        assert_eq!(summary.remaining, 375);
        assert_eq!(summary.waiting, 1);
    }

    #[test]
    fn home_preserves_hidden_positions_and_ignores_out_of_range_edits() {
        let mut layout = HomeLayout::default();
        layout.move_by(0, -1);
        layout.move_by(4, 1);
        layout.toggle(usize::MAX);
        assert_eq!(layout, HomeLayout::default());
        layout.toggle(0);
        layout.move_by(0, 1);
        assert_eq!(layout.blocks()[1], (Block::Recent, false));
        layout.toggle(1);
        assert_eq!(layout.blocks()[1], (Block::Recent, true));
    }

    #[test]
    fn disabled_friends_take_no_row_and_keep_their_slot_on_reorder() {
        let mut layout = HomeLayout::default();
        layout.toggle(2);
        assert_eq!(
            layout
                .editor_rows(false)
                .map(|(_, b, _)| b)
                .collect::<Vec<_>>(),
            [
                Block::Recent,
                Block::Downloads,
                Block::Notes,
                Block::Collection
            ]
        );
        layout.move_editor_row(2, -1, false);
        assert_eq!(layout.blocks()[1], (Block::Notes, true));
        assert_eq!(layout.blocks()[2], (Block::Friends, false));
        assert_eq!(layout.blocks()[3], (Block::Downloads, true));
        layout.move_editor_row(1, 1, false);
        assert_eq!(
            layout.editor_rows(true).nth(2),
            Some((2, Block::Friends, false))
        );
        assert_eq!(layout.blocks()[3], (Block::Notes, true));
    }

    #[test]
    fn recent_is_bounded_stable_and_never_uses_unplayed_games() {
        let mut games: Vec<_> = (1..=8).map(game).collect();
        games[0].last_played = None;
        games[1].last_played = Some(0);
        games[2].last_played = Some(8);
        assert!(recent_games(&games[..2], &Streaks::new()).is_empty());
        let ids: Vec<_> = recent_games(&games, &Streaks::new())
            .iter()
            .map(|g| g.app_id)
            .collect();
        assert_eq!(ids, [3, 8, 7, 6, 5]);
    }

    #[test]
    fn previews_filter_hidden_and_missing_games_and_bound_unicode_notes() {
        let games: Vec<_> = (1..=6).map(game).collect();
        let mut profile = Profile::default();
        profile.hidden.insert(1);
        profile
            .collections
            .insert("Кооп".into(), [1, 2, 4, 7].into());
        profile.home.pinned = Some("Кооп".into());
        profile.set_note(1, "hidden");
        profile.set_note(2, "  Глава 2\r\nСекрет");
        profile.set_note(3, &"🎮".repeat(300));
        profile.set_note(7, "missing");
        let preview = profile.home_preview(&games, &Streaks::new());
        assert!(preview.recent.iter().all(|game| game.app_id != 1));
        assert_eq!(preview.pinned, [&games[1], &games[3]]);
        assert_eq!(preview.notes.len(), 2);
        assert_eq!(preview.notes[0], (&games[1], "Глава 2"));
        assert_eq!(preview.notes[1].1.chars().count(), 120);
        for index in 0..profile.home.blocks().len() {
            profile.home.toggle(index);
        }
        let empty = profile.home_preview(&games, &Streaks::new());
        assert!(empty.recent.is_empty() && empty.notes.is_empty() && empty.pinned.is_empty());
    }
}
