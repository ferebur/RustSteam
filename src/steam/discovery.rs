//! Discovery of the Steam installation and its library folders.
//!
//! The Steam root is located through the registry with a fallback to the
//! default install directory (Windows only), or taken from the optional
//! user-specified override of the Settings section ([`resolve_steam_root`]).
//! The library list itself comes from `steamapps\libraryfolders.vdf`, parsed
//! by [`crate::steam::library::parse_library_folders`].
//!
//! The filesystem part ([`discover_libraries`]) takes the Steam root as a
//! parameter and never touches the registry, so it can be tested against
//! temporary folders without a real Steam installation.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::steam::library::{parse_library_folders, ParseError};

const STEAM_APPS_DIR: &str = "steamapps";
const LIBRARY_FOLDERS_FILE: &str = "libraryfolders.vdf";
#[cfg(windows)]
const DEFAULT_STEAM_DIR: &str = r"C:\Program Files (x86)\Steam";

/// Error returned when the Steam library folders cannot be discovered.
#[derive(Debug)]
pub enum DiscoveryError {
    /// No Steam installation was found on this machine.
    SteamNotFound,
    /// The user-specified Steam path override does not point to an existing
    /// directory.
    OverrideInvalid { path: PathBuf },
    /// The manually selected games directory is missing or not a Steam library.
    GamesPathInvalid { path: PathBuf },
    /// `steamapps\libraryfolders.vdf` does not exist under the Steam root.
    LibraryFoldersNotFound { path: PathBuf },
    /// `libraryfolders.vdf` exists but could not be read.
    ReadLibraryFolders {
        path: PathBuf,
        source: std::io::Error,
    },
    /// `libraryfolders.vdf` exists but does not contain valid VDF.
    ParseLibraryFolders(ParseError),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiscoveryError::SteamNotFound => write!(f, "Steam installation not found"),
            DiscoveryError::OverrideInvalid { path } => {
                write!(f, "invalid Steam path override: {}", path.display())
            }
            DiscoveryError::GamesPathInvalid { path } => {
                write!(f, "каталог игр Steam недоступен: {}", path.display())
            }
            DiscoveryError::LibraryFoldersNotFound { path } => {
                write!(f, "{} not found", path.display())
            }
            DiscoveryError::ReadLibraryFolders { path, source } => {
                write!(f, "failed to read {}: {source}", path.display())
            }
            DiscoveryError::ParseLibraryFolders(err) => {
                write!(f, "failed to parse libraryfolders.vdf: {err}")
            }
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DiscoveryError::ReadLibraryFolders { source, .. } => Some(source),
            DiscoveryError::ParseLibraryFolders(err) => Some(err),
            DiscoveryError::SteamNotFound | DiscoveryError::OverrideInvalid { .. } => None,
            DiscoveryError::LibraryFoldersNotFound { .. }
            | DiscoveryError::GamesPathInvalid { .. } => None,
        }
    }
}

impl From<ParseError> for DiscoveryError {
    fn from(err: ParseError) -> Self {
        DiscoveryError::ParseLibraryFolders(err)
    }
}

/// Discovers the library folders of the Steam installation rooted at
/// `steam_root`.
///
/// Reads `<steam_root>\steamapps\libraryfolders.vdf`, extracts the library
/// paths, appends the Steam root itself when the file does not list it,
/// removes duplicates (compared case-insensitively and without a trailing
/// slash) and keeps only paths that exist as directories.
pub fn discover_libraries(steam_root: &Path) -> Result<Vec<PathBuf>, DiscoveryError> {
    let vdf_path = steam_root.join(STEAM_APPS_DIR).join(LIBRARY_FOLDERS_FILE);
    let content = match fs::read_to_string(&vdf_path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(DiscoveryError::LibraryFoldersNotFound { path: vdf_path });
        }
        Err(err) => {
            return Err(DiscoveryError::ReadLibraryFolders {
                path: vdf_path,
                source: err,
            });
        }
    };

    let mut folders = parse_library_folders(&content)?;
    // The Steam directory is always a library root, even when an old vdf
    // does not list it.
    folders.push(steam_root.to_path_buf());

    let mut seen = HashSet::new();
    let mut libraries = Vec::new();
    for folder in folders {
        if seen.insert(normalize_key(&folder)) && folder.is_dir() {
            libraries.push(folder);
        }
    }
    Ok(libraries)
}

/// Comparison key for deduplication: lowercase text without trailing slashes.
fn normalize_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches(['\\', '/'])
        .to_lowercase()
}

/// Locates the Steam installation directory on this machine.
///
/// Checks, in order:
///
/// 1. `HKCU\Software\Valve\Steam`, value `SteamPath`;
/// 2. `HKLM\SOFTWARE\WOW6432Node\Valve\Steam`, value `InstallPath`;
/// 3. the default directory `C:\Program Files (x86)\Steam`.
///
/// The first candidate that exists as a directory wins. `Ok(None)` means no
/// Steam installation was found — a normal state on a machine without Steam,
/// so it is not reported as an error.
#[cfg(windows)]
pub fn find_steam_root() -> Result<Option<PathBuf>, DiscoveryError> {
    use winreg::{HKCU, HKLM};

    if let Some(path) = registry_dir(HKCU, r"Software\Valve\Steam", "SteamPath") {
        return Ok(Some(path));
    }
    if let Some(path) = registry_dir(HKLM, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath") {
        return Ok(Some(path));
    }
    let default_dir = PathBuf::from(DEFAULT_STEAM_DIR);
    if default_dir.is_dir() {
        Ok(Some(default_dir))
    } else {
        Ok(None)
    }
}

/// Reads a path value from a registry key and returns it when it points to an
/// existing directory. Any registry problem (missing key, missing value,
/// access denied) simply means "try the next candidate".
#[cfg(windows)]
fn registry_dir(key: &winreg::RegKey, subkey: &str, value: &str) -> Option<PathBuf> {
    let key = key.open_subkey(subkey).ok()?;
    let path: String = key.get_value(value).ok()?;
    let path = PathBuf::from(path);
    path.is_dir().then_some(path)
}

/// Resolves the Steam root directory, honouring the optional override.
///
/// With `Some(override_root)` the override is used as-is when it points to an
/// existing directory and the registry is not consulted; otherwise
/// [`DiscoveryError::OverrideInvalid`] is returned. With `None` the automatic
/// detection ([`find_steam_root`]) runs and [`DiscoveryError::SteamNotFound`]
/// is returned when no installation exists.
#[cfg(windows)]
pub fn resolve_steam_root(override_root: Option<&Path>) -> Result<PathBuf, DiscoveryError> {
    match override_root {
        Some(root) if root.is_dir() => Ok(root.to_path_buf()),
        Some(root) => Err(DiscoveryError::OverrideInvalid {
            path: root.to_path_buf(),
        }),
        None => find_steam_root()?.ok_or(DiscoveryError::SteamNotFound),
    }
}

/// Discovers all existing Steam library folders on this machine, honouring
/// the optional user-specified Steam path override (see
/// [`resolve_steam_root`]).
///
/// Returns [`DiscoveryError::SteamNotFound`] when no installation exists and
/// [`DiscoveryError::OverrideInvalid`] when the override points nowhere, so
/// callers can tell the failure reasons apart.
#[cfg(windows)]
pub fn discover_library_folders_with(
    override_root: Option<&Path>,
) -> Result<Vec<PathBuf>, DiscoveryError> {
    let steam_root = resolve_steam_root(override_root)?;
    discover_libraries(&steam_root)
}

/// Resolves an existing library, steamapps or steamapps\common to the root
/// expected by both manifest scanners.
pub fn games_library_root(path: &Path) -> Option<&Path> {
    if !path.is_absolute() || !path.is_dir() {
        return None;
    }
    if path.join(STEAM_APPS_DIR).is_dir() {
        return Some(path);
    }
    let apps = if path.file_name()?.eq_ignore_ascii_case("common") {
        path.parent()?
    } else {
        path
    };
    if apps.file_name()?.eq_ignore_ascii_case(STEAM_APPS_DIR) {
        apps.parent()
    } else {
        None
    }
}

/// Steam installation and library roots used for one scan.
#[derive(Debug)]
pub struct LibraryFolders {
    /// Resolved Steam installation, independent of the additional games folder.
    pub steam_root: Option<PathBuf>,
    /// Unique libraries in scan order, with the selected library first.
    pub libraries: Vec<PathBuf>,
    /// One source failed, but the other can still supply games.
    pub warning: Option<DiscoveryError>,
}

/// Combines Steam's library list with the user's optional games folder.
///
/// # Errors
/// Returns a discovery error when neither source can be read.
#[cfg(windows)]
pub fn discover_for_settings(
    settings: &crate::settings::Settings,
) -> Result<LibraryFolders, DiscoveryError> {
    let mut steam_root = None;
    let automatic = resolve_steam_root(settings.steam_path.as_deref()).and_then(|root| {
        let result = discover_libraries(&root);
        steam_root = Some(root);
        result
    });
    let (mut libraries, mut warning) = match automatic {
        Ok(libraries) => (libraries, None),
        Err(err) if settings.games_path.is_some() => (Vec::new(), Some(err)),
        Err(err) => return Err(err),
    };
    if let Some(path) = &settings.games_path {
        if let Some(root) = games_library_root(path) {
            let key = normalize_key(root);
            libraries.retain(|other| normalize_key(other) != key);
            libraries.insert(0, root.to_path_buf());
        } else {
            let err = DiscoveryError::GamesPathInvalid { path: path.clone() };
            if libraries.is_empty() {
                return Err(err);
            }
            warning = Some(err);
        }
    }
    Ok(LibraryFolders {
        steam_root,
        libraries,
        warning,
    })
}

#[cfg(test)]
mod tests {
    use super::{discover_libraries, DiscoveryError};
    use std::fs;
    use std::path::{Path, PathBuf};

    /// Creates a fresh temporary directory that plays the role of a Steam
    /// root. It is wiped first so repeated runs never see stale state.
    fn temp_steam_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("ruststeam-discovery-{name}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("steamapps")).unwrap();
        root
    }

    /// Writes a `libraryfolders.vdf` in the current Steam format listing the
    /// given paths, escaping backslashes the way Steam does.
    fn write_library_folders_vdf(steam_root: &Path, paths: &[&Path]) {
        let mut vdf = String::from("\"libraryfolders\"\n{\n");
        for (index, path) in paths.iter().enumerate() {
            let escaped = path.to_string_lossy().replace('\\', "\\\\");
            vdf.push_str(&format!(
                "    \"{index}\"\n    {{\n        \"path\"  \"{escaped}\"\n    }}\n"
            ));
        }
        vdf.push_str("}\n");
        fs::write(steam_root.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
    }

    #[test]
    fn discovers_two_libraries() {
        let root = temp_steam_root("two-libraries");
        let lib1 = root.join("games1");
        let lib2 = root.join("games2");
        fs::create_dir_all(&lib1).unwrap();
        fs::create_dir_all(&lib2).unwrap();
        write_library_folders_vdf(&root, &[&lib1, &lib2]);

        let result = discover_libraries(&root).unwrap();

        // Both libraries in file order, then the Steam root itself.
        assert_eq!(result, vec![lib1, lib2, root.clone()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn filters_duplicates_and_missing_paths() {
        let root = temp_steam_root("duplicates");
        let lib = root.join("games");
        fs::create_dir_all(&lib).unwrap();
        let missing = root.join("no-such-library");
        // The same library as `lib`, but uppercased and with a trailing
        // slash; deduplication must recognise it as the same folder.
        let duplicate = PathBuf::from(format!("{}\\", lib.to_string_lossy().to_uppercase()));
        // The same library as `lib`, but with forward slashes instead of
        // backslashes; deduplication must recognise it as the same folder.
        let slash_duplicate = PathBuf::from(lib.to_string_lossy().replace('\\', "/"));

        write_library_folders_vdf(&root, &[&lib, &duplicate, &slash_duplicate, &missing]);

        let result = discover_libraries(&root).unwrap();

        // Only the first spelling of `lib` and the appended Steam root
        // survive; the duplicate and the missing path are dropped.
        assert_eq!(result, vec![lib, root.clone()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_library_folders_file_is_an_error() {
        // A Steam root without steamapps\libraryfolders.vdf is an abnormal
        // state, so discovery reports it instead of guessing a library list.
        let root = temp_steam_root("missing-vdf");

        let err = discover_libraries(&root).unwrap_err();

        assert!(matches!(err, DiscoveryError::LibraryFoldersNotFound { .. }));
        assert!(err.to_string().contains("libraryfolders.vdf"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn games_path_accepts_library_apps_and_common_only() {
        let root = temp_steam_root("games-path");
        let apps = root.join("steamapps");
        let common = apps.join("common");
        let game = common.join("Example");
        fs::create_dir_all(&game).unwrap();
        for path in [&root, &apps, &common] {
            assert_eq!(super::games_library_root(path), Some(root.as_path()));
        }
        assert_eq!(super::games_library_root(&game), None);
        assert_eq!(super::games_library_root(&root.join("missing")), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn manual_library_supplies_games_with_or_without_steam_library_list() {
        use crate::settings::Settings;
        use crate::steam::manifest::scan_installed_games;

        let root = temp_steam_root("manual");
        let extra = root.join("Games");
        let apps = extra.join("steamapps");
        let common = apps.join("common");
        let installed = common.join("7 Days To Die");
        fs::create_dir_all(&installed).unwrap();
        fs::write(
            apps.join("appmanifest_251570.acf"),
            r#""AppState" { "appid" "251570" "name" "7 Days to Die" "installdir" "7 Days To Die" "StateFlags" "4" }"#,
        ).unwrap();
        let settings = Settings {
            steam_path: Some(root.clone()),
            games_path: Some(common.clone()),
            ..Settings::default()
        };
        let result = super::discover_for_settings(&settings).unwrap();
        assert!(matches!(
            result.warning,
            Some(DiscoveryError::LibraryFoldersNotFound { .. })
        ));
        assert_eq!(result.libraries, std::slice::from_ref(&extra));
        let games = scan_installed_games(&result.libraries);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "7 Days to Die");

        for paths in [vec![root.as_path()], vec![root.as_path(), extra.as_path()]] {
            write_library_folders_vdf(&root, &paths);
            let result = super::discover_for_settings(&settings).unwrap();
            assert!(result.warning.is_none());
            assert_eq!(result.libraries, [extra.clone(), root.clone()]);
        }
        fs::remove_dir(&installed).unwrap();
        fs::remove_dir(&common).unwrap();
        write_library_folders_vdf(&root, &[]);
        let result = super::discover_for_settings(&settings).unwrap();
        assert_eq!(result.libraries, std::slice::from_ref(&root));
        assert!(matches!(
            result.warning,
            Some(DiscoveryError::GamesPathInvalid { .. })
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn override_is_used_when_it_is_a_directory() {
        let root = temp_steam_root("override-valid");

        let resolved = super::resolve_steam_root(Some(&root)).unwrap();

        // The override wins as-is; the registry is not consulted.
        assert_eq!(resolved, root);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn invalid_override_is_reported() {
        let missing = std::env::temp_dir().join("ruststeam-discovery-override-missing");
        let _ = fs::remove_dir_all(&missing);

        let err = super::resolve_steam_root(Some(&missing)).unwrap_err();

        assert!(matches!(err, DiscoveryError::OverrideInvalid { .. }));
        assert!(err.to_string().contains("override"));
    }
}
