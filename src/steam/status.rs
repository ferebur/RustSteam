//! Pure game-status logic derived from manifest fields.
//!
//! No I/O here: every decision is made from the `StateFlags`/`LastUpdated`
//! fields plus the id of the running game (if any) and the current time, so
//! the rules can be tested without Steam or a filesystem. Byte counters are
//! deliberately not an input: `BytesToDownload` is the size of the current
//! download job, not a status signal.

/// Bit in `StateFlags` that marks a game as fully installed.
const STATE_FLAGS_FULLY_INSTALLED: u32 = 4;
/// Bit in `StateFlags` that marks an update as required.
const STATE_FLAGS_UPDATE_REQUIRED: u32 = 2;
/// Bits in `StateFlags` for the stages of an in-progress update
/// (start, running, paused).
const STATE_FLAGS_UPDATE_IN_PROGRESS: u32 = 256 | 512 | 1024;
/// A game counts as recently updated when `LastUpdated` is younger than
/// this many seconds (2 hours).
const UPDATED_WINDOW_SECS: u64 = 2 * 60 * 60;

/// Count waiting updates in a deduplicated scan of installed games.
pub fn pending_updates(
    games: &[crate::steam::manifest::InstalledGame],
    running_app_id: Option<u32>,
) -> usize {
    games
        .iter()
        .filter(|game| waiting_for_update(game.app_id, game.state_flags, running_app_id))
        .count()
}

/// Reuse the same rule for the navigation counter and the downloads queue.
pub(crate) fn waiting_for_update(id: u32, flags: u32, running: Option<u32>) -> bool {
    Some(id) != running
        && flags & STATE_FLAGS_FULLY_INSTALLED != 0
        && flags & STATE_FLAGS_UPDATE_REQUIRED != 0
        && !update_in_progress(flags)
}

pub(super) fn update_in_progress(flags: u32) -> bool {
    flags & STATE_FLAGS_UPDATE_IN_PROGRESS != 0
}

/// The status RustSteam shows for a game, in priority order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameStatus {
    /// The game is currently running.
    Running,
    /// Steam reports a pending or in-progress update.
    NeedsUpdate,
    /// Fully installed and updated within the last two hours.
    Updated,
    /// Fully installed, no recent update.
    Installed,
}

/// Determines the status of a game from its manifest fields.
///
/// Priority: [`GameStatus::Running`], [`GameStatus::NeedsUpdate`],
/// [`GameStatus::Updated`], [`GameStatus::Installed`]. The update state comes
/// only from the `StateFlags` bits, never from the byte counters. A game
/// counts as recently updated when bit 4 is set and
/// `now_unix - last_updated < UPDATED_WINDOW_SECS`.
pub fn game_status(
    app_id: u32,
    state_flags: u32,
    last_updated: u64,
    running_app_id: Option<u32>,
    now_unix: u64,
) -> GameStatus {
    if running_app_id == Some(app_id) {
        return GameStatus::Running;
    }
    if state_flags & (STATE_FLAGS_UPDATE_REQUIRED | STATE_FLAGS_UPDATE_IN_PROGRESS) != 0 {
        return GameStatus::NeedsUpdate;
    }
    if state_flags & STATE_FLAGS_FULLY_INSTALLED != 0
        && now_unix.saturating_sub(last_updated) < UPDATED_WINDOW_SECS
    {
        return GameStatus::Updated;
    }
    GameStatus::Installed
}

#[cfg(test)]
mod tests {
    use super::{game_status, GameStatus};

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn fully_installed_without_recent_update_is_installed() {
        // Bit 4 alone never means NeedsUpdate; the byte counters are not an
        // input at all.
        assert_eq!(
            game_status(440, 4, NOW - 100_000, None, NOW),
            GameStatus::Installed
        );
    }

    #[test]
    fn update_required_bit_gives_needs_update() {
        // StateFlags 6 = fully installed + update required: the typical
        // "installed, update pending" manifest.
        assert_eq!(game_status(440, 6, NOW, None, NOW), GameStatus::NeedsUpdate);
    }

    #[test]
    fn update_stage_bits_give_needs_update() {
        for flags in [256, 512, 1024] {
            assert_eq!(
                game_status(440, flags, NOW, None, NOW),
                GameStatus::NeedsUpdate
            );
        }
    }

    #[test]
    fn updated_within_two_hours() {
        assert_eq!(
            game_status(440, 4, NOW - 119 * 60, None, NOW),
            GameStatus::Updated
        );
    }

    #[test]
    fn older_than_two_hours_is_installed() {
        assert_eq!(
            game_status(440, 4, NOW - 121 * 60, None, NOW),
            GameStatus::Installed
        );
    }

    #[test]
    fn running_wins_over_needs_update() {
        assert_eq!(
            game_status(440, 2, NOW, Some(440), NOW),
            GameStatus::Running
        );
    }

    #[test]
    fn a_different_running_game_does_not_count() {
        assert_eq!(
            game_status(440, 4, NOW - 100_000, Some(730), NOW),
            GameStatus::Installed
        );
    }
}
