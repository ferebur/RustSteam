//! Persistent application settings.
//!
//! Settings live in a tiny key=value file (default location:
//! `%APPDATA%\RustSteam\settings.ini`) so the app needs no configuration
//! framework. The only setting so far is the optional Steam path override
//! used by the Settings section; automatic detection stays the default.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Key of the Steam path override in the settings file.
const STEAM_PATH_KEY: &str = "steam_path";

/// Application settings, loaded from and saved to a settings file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Settings {
    /// User-specified Steam root. `None` means "detect automatically"
    /// (registry first, then the default install directory).
    pub steam_path: Option<PathBuf>,
}

impl Settings {
    /// Loads settings from `path`.
    ///
    /// A missing file is not an error: it means "no settings saved yet", so
    /// the defaults are returned. Comments (`#...`) and unknown keys are
    /// ignored; only [`STEAM_PATH_KEY`] carries meaning.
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
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(value) = line.strip_prefix(&format!("{STEAM_PATH_KEY}=")) {
                let value = value.trim();
                settings.steam_path = if value.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value))
                };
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
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let content = format!(
            "# RustSteam settings, generated automatically.\n{STEAM_PATH_KEY}={steam_path}\n"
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

    /// Default location of the settings file: `%APPDATA%\RustSteam\settings.ini`.
    ///
    /// Fails when the `APPDATA` environment variable is missing, which on
    /// Windows should never happen.
    pub fn default_path() -> io::Result<PathBuf> {
        let appdata = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "APPDATA environment variable is not set",
                )
            })?;
        Ok(PathBuf::from(appdata)
            .join("RustSteam")
            .join("settings.ini"))
    }
}

#[cfg(test)]
mod tests {
    use super::{Settings, STEAM_PATH_KEY};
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
    fn roundtrips_the_steam_override() {
        let path = temp_settings_path("roundtrip");
        let settings = Settings {
            steam_path: Some(PathBuf::from(r"C:\Steam")),
        };

        settings.save(&path).unwrap();

        assert_eq!(Settings::load(&path).unwrap(), settings);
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
