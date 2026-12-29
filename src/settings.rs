//! Persistent application settings.
//!
//! Settings live in a tiny key=value file (default location:
//! `%APPDATA%\RustSteam\settings.ini`) so the app needs no configuration
//! framework. Both paths are optional and can be reset independently.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Key of the Steam path override in the settings file.
const STEAM_PATH_KEY: &str = "steam_path";
const GAMES_PATH_KEY: &str = "games_path";
const CARD_HOVER_KEY: &str = "card_hover";
const LIQUID_GLASS_KEY: &str = "liquid_glass";
const FRIENDS_KEY: &str = "experimental_friends";
const TRAY_KEY: &str = "close_to_tray";

/// Card effects are opt-in and stored separately from the versioned profile.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CardHover {
    #[default]
    None,
    Lift,
    Glass,
    Tilt,
}

impl CardHover {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Lift,
            2 => Self::Glass,
            3 => Self::Tilt,
            _ => Self::None,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::None => 0,
            Self::Lift => 1,
            Self::Glass => 2,
            Self::Tilt => 3,
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "lift" => Self::Lift,
            "glass" => Self::Glass,
            "tilt" => Self::Tilt,
            _ => Self::None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Lift => "lift",
            Self::Glass => "glass",
            Self::Tilt => "tilt",
        }
    }
}

/// Application settings, loaded from and saved to a settings file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Settings {
    /// User-specified Steam root. `None` means "detect automatically"
    /// (registry first, then the default install directory).
    pub steam_path: Option<PathBuf>,
    /// Additional Steam library, its steamapps folder or steamapps\common.
    pub games_path: Option<PathBuf>,
    pub card_hover: CardHover,
    pub liquid_glass: bool,
    pub experimental_friends: bool,
    pub close_to_tray: bool,
}

impl Settings {
    /// Loads settings from `path`.
    ///
    /// A missing file is not an error: it means "no settings saved yet", so
    /// the defaults are returned. Comments (`#...`) and unknown keys are
    /// ignored. Older files without a games path keep automatic discovery.
    pub fn load(path: &Path) -> io::Result<Settings> {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(Settings::default());
            }
            Err(err) => return Err(err),
        };

        let mut settings = Settings::default();
        for line in content.lines() {
            let line = line.trim();
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let path = || (!value.is_empty()).then(|| PathBuf::from(value));
            match key {
                STEAM_PATH_KEY => settings.steam_path = path(),
                GAMES_PATH_KEY => settings.games_path = path(),
                CARD_HOVER_KEY => settings.card_hover = CardHover::parse(value),
                LIQUID_GLASS_KEY => settings.liquid_glass = value == "true",
                FRIENDS_KEY => settings.experimental_friends = value == "true",
                TRAY_KEY => settings.close_to_tray = value == "true",
                _ => {}
            }
        }
        Ok(settings)
    }

    /// Saves the settings to `path`, creating parent directories as needed.
    ///
    /// The file is rewritten from scratch; an unset override writes an empty
    /// value so a previously saved path does not linger.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let steam_path = self
            .steam_path
            .as_deref()
            .unwrap_or(Path::new(""))
            .display();
        let games_path = self
            .games_path
            .as_deref()
            .unwrap_or(Path::new(""))
            .display();
        let content = format!(
            "# RustSteam settings, generated automatically.\n{STEAM_PATH_KEY}={steam_path}\n{GAMES_PATH_KEY}={games_path}\n{CARD_HOVER_KEY}={}\n{LIQUID_GLASS_KEY}={}\n{TRAY_KEY}={}\n{FRIENDS_KEY}={}\n",
            self.card_hover.key(),
            self.liquid_glass,
            self.close_to_tray,
            self.experimental_friends
        );
        fs::write(path, content)
    }

    /// Whether `path` looks like a Steam installation root: an existing
    /// directory that contains a `steamapps` subdirectory.
    ///
    /// Used by the Settings section to reject obviously wrong overrides
    /// before they are saved; automatic detection stays registry-based.
    pub fn looks_like_steam_root(path: &Path) -> bool {
        path.is_dir() && path.join("steamapps").is_dir()
    }

    /// Use the roaming profile normally, and a sibling folder for QA.
    pub fn default_path() -> io::Result<PathBuf> {
        crate::data::profile_folder()
            .map(|dir| dir.join("settings.ini"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No client data folder"))
    }
}

#[cfg(test)]
mod tests {
    use super::{CardHover, Settings, STEAM_PATH_KEY};
    use std::fs;
    use std::path::PathBuf;

    /// Fresh temporary file path that is wiped first so repeated runs never
    /// see stale state.
    fn temp_settings_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ruststeam-settings-{name}.ini"));
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn paths_roundtrip_and_reset_independently() {
        let path = temp_settings_path("roundtrip");
        fs::write(&path, "steam_path=C:\\Steam\n").unwrap();
        let mut settings = Settings::load(&path).unwrap();
        assert_eq!(settings.steam_path, Some(PathBuf::from(r"C:\Steam")));
        assert_eq!(settings.games_path, None);

        settings.games_path = Some(PathBuf::from(r"D:\Мои игры=Steam\steamapps\common"));
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        settings.steam_path = None;
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        settings.games_path = None;
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn experimental_friends_off_for_legacy_and_saved_only_after_opt_in() {
        let path = temp_settings_path("friends-experimental");
        for (input, expected) in [
            ("liquid_glass=true", false),
            ("experimental_friends=true", true),
            ("experimental_friends=maybe", false),
        ] {
            fs::write(&path, input).unwrap();
            let settings = Settings::load(&path).unwrap();
            settings.save(&path).unwrap();
            let encoded = fs::read_to_string(&path).unwrap();
            assert!(
                encoded
                    .lines()
                    .any(|line| line == format!("experimental_friends={expected}")),
                "{encoded}"
            );
        }
        let _ = fs::remove_file(path);
    }

    #[test]
    fn tray_is_opt_in_and_independent_of_appearance() {
        let path = temp_settings_path("close-to-tray");
        fs::write(&path, "liquid_glass=true\n").unwrap();
        let mut settings = Settings::load(&path).unwrap();
        assert!(!settings.close_to_tray);
        settings.close_to_tray = true;
        settings.liquid_glass = false;
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn card_hover_preference_survives_saving_steam_paths() {
        let path = temp_settings_path("card-hover");
        fs::write(&path, "card_hover=tilt\nsteam_path=C:\\Steam\n").unwrap();
        let mut settings = Settings::load(&path).unwrap();
        assert_eq!(settings.card_hover, CardHover::Tilt);
        settings.games_path = Some(PathBuf::from(r"D:\Library"));
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        assert!(fs::read_to_string(&path)
            .unwrap()
            .lines()
            .any(|line| line == "card_hover=tilt"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn card_hover_round_trips_and_ignores_future_values() {
        let path = temp_settings_path("hover-modes");
        for index in 0..=3 {
            let settings = Settings {
                card_hover: CardHover::from_index(index),
                liquid_glass: index % 2 == 1,
                ..Settings::default()
            };
            settings.save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), settings);
            assert_eq!(settings.card_hover.index(), index);
        }
        fs::write(&path, "card_hover=unknown\n").unwrap();
        assert_eq!(Settings::load(&path).unwrap().card_hover, CardHover::None);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_the_default() {
        let path = temp_settings_path("missing");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    }

    #[test]
    fn ignores_comments_and_unknown_keys() {
        let path = temp_settings_path("comments");
        fs::write(&path, "# comment\ntheme=dark\n\n").unwrap();

        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn empty_value_clears_the_override() {
        let path = temp_settings_path("empty");
        fs::write(&path, format!("{STEAM_PATH_KEY}=\n")).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());

        // Saving without an override writes an empty value, so a previously
        // saved path does not linger after a reset.
        Settings::default().save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn save_creates_parent_directories() {
        let root = std::env::temp_dir().join("ruststeam-settings-nested");
        let _ = fs::remove_dir_all(&root);
        let path = root.join("settings.ini");

        Settings {
            steam_path: Some(PathBuf::from(r"C:\Steam")),
            ..Settings::default()
        }
        .save(&path)
        .unwrap();

        assert!(path.is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn validates_steam_root_candidates() {
        let root = std::env::temp_dir().join("ruststeam-settings-validate");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("steamapps")).unwrap();
        let plain_dir = root.join("plain");
        fs::create_dir_all(&plain_dir).unwrap();

        // A directory with `steamapps` inside is a plausible Steam root.
        assert!(Settings::looks_like_steam_root(&root));
        // A directory without `steamapps` is not.
        assert!(!Settings::looks_like_steam_root(&plain_dir));
        // Neither is a plain file.
        assert!(!Settings::looks_like_steam_root(&root.join("steamapps")));

        let _ = fs::remove_dir_all(&root);
    }
}
