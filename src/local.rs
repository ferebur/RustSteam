//! Shortcuts to user-selected Windows executables. These are never Steam URLs.
use crate::profile::Profile;
use crate::steam::manifest::InstalledGame;
use std::path::{Component, Path};
use std::process::{Child, Command};

// Keep local keys positive, distinct from installed AppIDs and exactly
// representable when a UI expression converts a number to a float.
const FIRST_ID: u32 = 1 << 30;
const STEP: u32 = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalGame {
    pub path: String,
    pub last_played: u64,
    /// Logical bytes at the last approved scan. Zero for manual shortcuts.
    pub size_on_disk: u64,
}

impl LocalGame {
    pub fn from_file(path: String) -> Result<Self, &'static str> {
        let game = Self {
            path,
            last_played: 0,
            size_on_disk: 0,
        };
        if !game.valid_path() || !Path::new(&game.path).is_file() {
            return Err("Выберите доступный EXE на локальном диске.");
        }
        Ok(game)
    }

    pub(crate) fn valid_path(&self) -> bool {
        let path = Path::new(&self.path);
        let bytes = self.path.as_bytes();
        self.path.len() <= 32767 * 4
            && !self.path.chars().any(char::is_control)
            && matches!(bytes, [drive, b':', b'\\' | b'/', rest @ ..] if drive.is_ascii_alphabetic() && !rest.contains(&b':'))
            && !path.components().any(|c| c == Component::ParentDir)
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }

    pub(crate) fn valid_record(&self, id: u32) -> bool {
        (FIRST_ID..=i32::MAX as u32).contains(&id) && id.is_multiple_of(STEP) && self.valid_path()
    }

    pub fn entry(&self, id: u32) -> InstalledGame {
        let path = Path::new(&self.path);
        InstalledGame {
            app_id: id,
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            last_played: (self.last_played != 0).then_some(self.last_played),
            library: path.parent().map(Path::to_owned).unwrap_or_default(),
            install_dir: String::new(),
            size_on_disk: self.size_on_disk,
            last_updated: 0,
            bytes_to_download: 0,
            state_flags: 0,
        }
    }

    /// No shell, command-line arguments, automatic launch or executable lookup.
    pub fn launch(&self) -> std::io::Result<Child> {
        let path = Path::new(&self.path);
        if !self.valid_path() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        if !path.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        Command::new(path)
            .current_dir(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)
            .spawn()
    }
}

impl Profile {
    /// Only a clean, fully installed Steam game can use its explicit override.
    /// Unknown flags and all update states stay with the Steam client.
    pub fn direct_target(&self, game: &InstalledGame) -> Option<&LocalGame> {
        const FULLY_INSTALLED: u32 = 4;
        if game.state_flags != FULLY_INSTALLED {
            return None;
        }
        self.direct_games.get(&game.app_id)
    }

    pub fn add_local(
        &mut self,
        game: LocalGame,
        installed: &[InstalledGame],
    ) -> Result<u32, &'static str> {
        if !game.valid_path() {
            return Err("Проверьте путь к EXE.");
        }
        let normalized = game.path.to_lowercase().replace('/', "\\");
        if self
            .local_games
            .values()
            .any(|existing| existing.path.to_lowercase().replace('/', "\\") == normalized)
        {
            return Err("Игра уже добавлена. Проверьте также раздел «Скрытые».");
        }
        let id = (FIRST_ID..=i32::MAX as u32)
            .step_by(STEP as usize)
            .find(|id| {
                !self.local_games.contains_key(id)
                    && !self.direct_games.contains_key(id)
                    && !installed.iter().any(|game| game.app_id == *id)
                    && !self.designs.contains_key(id)
                    && !self.notes.contains_key(id)
                    && !self.favorites.contains(id)
                    && !self.hidden.contains(id)
                    && !self.collections.values().any(|set| set.contains(id))
            })
            .ok_or("Нет свободного номера для игры.")?;
        self.local_games.insert(id, game);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(path: &str) -> LocalGame {
        LocalGame {
            path: path.into(),
            last_played: 0,
            size_on_disk: 0,
        }
    }

    #[test]
    fn only_absolute_drive_executables_can_be_added() {
        for bad in [
            r"game.exe",
            r"D:game.exe",
            r"D:\..\game.exe",
            r"\\host\share\game.exe",
            r"D:\game.url",
            r"D:\game.bat",
            r"D:\game.exe -play",
            r"D:\x:other.exe",
            "D:\\game\nx.exe",
        ] {
            assert!(!sample(bad).valid_path(), "{bad}");
        }
        assert!(sample(r"D:\Мои игры\Game (2).EXE").valid_path());
    }

    #[test]
    fn stable_keys_skip_steam_and_existing_metadata_and_reject_duplicates() {
        let mut p = Profile::default();
        p.favorites.insert(FIRST_ID);
        let game = sample(r"D:\Игры\One.exe");
        let id = p
            .add_local(game.clone(), &[game.entry(FIRST_ID + STEP)])
            .unwrap();
        assert_eq!(id, FIRST_ID + 2 * STEP);
        assert_eq!(game.entry(id).name, "One");
        assert_eq!(game.entry(id).last_played, None);
        assert!(p.add_local(sample("d:/игры/ONE.EXE"), &[]).is_err());
        assert_eq!(p.local_games.len(), 1);
    }
}
