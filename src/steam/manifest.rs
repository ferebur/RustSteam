//! Parsing of Steam's per-game `appmanifest_*.acf` files.
//!
//! Every game has a manifest in `<library>\steamapps\appmanifest_<appid>.acf`.
//! The file is VDF with a single root object `"AppState"`; only the fields
//! listed below are read and everything else is ignored:
//!
//! ```text
//! "AppState"
//! {
//!     "appid"           "440"
//!     "name"            "Team Fortress 2"
//!     "installdir"      "Team Fortress 2"
//!     "StateFlags"      "4"
//!     "BytesToDownload" "0"
//!     "BytesDownloaded" "0"
//! }
//! ```
//!
//! [`parse_app_manifest`] is pure and works on a `&str` only.
//! [`scan_installed_games`] walks the given library folders, collects the
//! manifests of fully installed games and returns them sorted by name.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::steam::library::{tokenize, ParseError, Token};

const STEAM_APPS_DIR: &str = "steamapps";
const MANIFEST_PREFIX: &str = "appmanifest_";
const MANIFEST_SUFFIX: &str = ".acf";
const APP_STATE_KEY: &str = "AppState";
/// Bit in `StateFlags` that marks a game as fully installed.
const STATE_FLAGS_FULLY_INSTALLED: u32 = 4;

/// The fields of an `appmanifest_*.acf` file that RustSteam reads.
#[derive(Debug, Clone, PartialEq)]
pub struct AppManifest {
    /// Steam application id (`appid`).
    pub app_id: u32,
    /// Display name of the game (`name`).
    pub name: String,
    /// Install directory inside the library (`installdir`).
    pub install_dir: String,
    /// Size on disk in bytes (`SizeOnDisk`); `0` when missing or unparsable.
    pub size_on_disk: u64,
    /// Last played timestamp (`LastPlayed`); `None` when missing.
    pub last_played: Option<u64>,
    /// Raw `StateFlags` value; `0` when missing or unparsable.
    pub state_flags: u32,
    /// Unix timestamp of the last update (`LastUpdated`); `0` when missing
    /// or unparsable.
    pub last_updated: u64,
    /// Total size in bytes of the current download job (`BytesToDownload`);
    /// `0` when missing or unparsable. This is the job size, not the
    /// remainder: remainder = `bytes_to_download - bytes_downloaded`.
    pub bytes_to_download: u64,
    /// Bytes received so far of the current download job (`BytesDownloaded`);
    /// `0` when missing or unparsable.
    pub bytes_downloaded: u64,
}

impl AppManifest {
    /// Resolve placeholders only during scans, keeping parsing free of I/O.
    pub(super) fn resolve_name(&mut self) {
        self.resolve_name_with(registered_name);
    }

    fn resolve_name_with(&mut self, lookup: impl FnOnce(u32) -> Option<String>) {
        if !needs_name(&self.name, self.app_id) {
            return;
        }
        if let Some(title) = lookup(self.app_id) {
            self.name = title;
        } else if self.app_id == 4000 {
            // The folder "GarrysMod" loses both punctuation and spacing.
            self.name = "Garry's Mod".into();
        } else if !needs_name(&self.install_dir, self.app_id) {
            self.name.clone_from(&self.install_dir);
        }
    }

    /// A game counts as fully installed when bit 4 of `StateFlags` is set.
    fn is_fully_installed(&self) -> bool {
        self.state_flags & STATE_FLAGS_FULLY_INSTALLED != 0
    }

    /// Only a job in progress with a known total can report a remainder.
    pub(super) fn active_remaining(&self) -> Option<u64> {
        (super::status::update_in_progress(self.state_flags) && self.bytes_to_download > 0)
            .then(|| self.bytes_to_download.saturating_sub(self.bytes_downloaded))
    }
}

fn needs_name(name: &str, app_id: u32) -> bool {
    let name = name.trim();
    name.is_empty()
        || name.split_once('_').is_some_and(|(prefix, id)| {
            prefix.eq_ignore_ascii_case("appid") && id.parse::<u32>() == Ok(app_id)
        })
}

#[cfg(windows)]
fn registered_name(app_id: u32) -> Option<String> {
    let read = |root: &winreg::RegKey, path: String, field: &str| {
        let title: String = root.open_subkey(path).ok()?.get_value(field).ok()?;
        (!needs_name(&title, app_id)).then_some(title)
    };
    read(
        winreg::HKCU,
        format!(r"Software\Valve\Steam\Apps\{app_id}"),
        "Name",
    )
    .or_else(|| {
        read(
            winreg::HKLM,
            format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App {app_id}"),
            "DisplayName",
        )
    })
}

#[cfg(not(windows))]
fn registered_name(_: u32) -> Option<String> {
    None
}

/// A game found in a library, together with the library it lives in.
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledGame {
    /// Steam application id.
    pub app_id: u32,
    /// Display name of the game.
    pub name: String,
    /// Install directory inside the library.
    pub install_dir: String,
    /// Size on disk in bytes.
    pub size_on_disk: u64,
    /// Last played timestamp, if ever played.
    pub last_played: Option<u64>,
    /// Library folder the game belongs to.
    pub library: PathBuf,
    /// Bytes still to download; `0` when the game is fully up to date.
    /// Non-zero while Steam is updating the game.
    pub bytes_to_download: u64,
    /// Raw `StateFlags` value; `0` when missing or unparsable. Feeds the
    /// game-status logic in [`crate::steam::status`].
    pub state_flags: u32,
    /// Unix timestamp of the last update (`LastUpdated`); `0` when missing
    /// or unparsable. Feeds the game-status logic in [`crate::steam::status`].
    pub last_updated: u64,
}

/// Returns the most recently played installed game. Steam uses zero when
/// there is no play history. Missing timestamps carry the same meaning.
pub fn most_recent_game(games: &[InstalledGame]) -> Option<&InstalledGame> {
    games
        .iter()
        .filter(|game| game.last_played.is_some_and(|time| time > 0))
        .max_by_key(|game| game.last_played)
}

/// Parses the content of an `appmanifest_*.acf` file.
///
/// Reads the `"AppState"` object and extracts `appid`, `name`, `installdir`,
/// `SizeOnDisk`, `LastPlayed`, `StateFlags`, `LastUpdated` and
/// `BytesToDownload`; every other field is ignored.
/// `appid`, `name` and `installdir` are required — a missing or unparsable
/// `appid` is reported as [`ParseError::InvalidEntry`]. All numbers are
/// strings in the file; unparsable optional numbers fall back to `0` / `None`.
pub fn parse_app_manifest(acf: &str) -> Result<AppManifest, ParseError> {
    let tokens = tokenize(acf)?;

    let mut app_id: Option<u32> = None;
    let mut name: Option<String> = None;
    let mut install_dir: Option<String> = None;
    let mut size_on_disk = 0u64;
    let mut last_played: Option<u64> = None;
    let mut state_flags = 0u32;
    let mut last_updated = 0u64;
    let mut bytes_to_download = 0u64;
    let mut bytes_downloaded = 0u64;

    visit_app_state_fields(&tokens, |key, value| {
        if key.eq_ignore_ascii_case("appid") {
            app_id = value.parse().ok();
        } else if key.eq_ignore_ascii_case("name") {
            name = Some(value.to_owned());
        } else if key.eq_ignore_ascii_case("installdir") {
            install_dir = Some(value.to_owned());
        } else if key.eq_ignore_ascii_case("sizeondisk") {
            size_on_disk = value.parse().unwrap_or(0);
        } else if key.eq_ignore_ascii_case("lastplayed") {
            last_played = value.parse().ok();
        } else if key.eq_ignore_ascii_case("stateflags") {
            state_flags = value.parse().unwrap_or(0);
        } else if key.eq_ignore_ascii_case("lastupdated") {
            last_updated = value.parse().unwrap_or(0);
        } else if key.eq_ignore_ascii_case("bytestodownload") {
            bytes_to_download = value.parse().unwrap_or(0);
        } else if key.eq_ignore_ascii_case("bytesdownloaded") {
            bytes_downloaded = value.parse().unwrap_or(0);
        }
    })?;

    Ok(AppManifest {
        app_id: app_id.ok_or(ParseError::InvalidEntry("appid"))?,
        name: name.ok_or(ParseError::InvalidEntry("name"))?,
        install_dir: install_dir.ok_or(ParseError::InvalidEntry("installdir"))?,
        size_on_disk,
        last_played,
        state_flags,
        last_updated,
        bytes_to_download,
        bytes_downloaded,
    })
}

/// Scans the given library folders for fully installed games.
///
/// For every library, reads `<library>\steamapps\appmanifest_*.acf`, skips
/// unreadable and broken files, keeps only games whose `StateFlags` bit 4 is
/// set and the install folder is not known to be missing. A verified copy
/// wins over an inaccessible one. Equal copies retain library order.
pub fn scan_installed_games(libraries: &[PathBuf]) -> Vec<InstalledGame> {
    scan_library(libraries).games
}

/// One pass over the manifests for both the library and the home page.
#[derive(Debug, Default)]
pub struct LibraryScan {
    pub games: Vec<InstalledGame>,
    /// Bytes left per active app, including games still being installed.
    pub remaining: BTreeMap<u32, u64>,
}

enum Installation {
    Present,
    Missing,
    Unavailable,
}

// A manifest can outlive its installation. Only a reachable common directory
// can establish absence. Preserve offline mounts and inaccessible junctions.
// This runs on the existing library worker and never enumerates game contents.
fn installation(common: &Path, dir: &str) -> Installation {
    if dir.contains(':')
        || dir
            .split(['/', '\\'])
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return Installation::Missing;
    }
    let path = common.join(dir);
    match fs::metadata(&path) {
        Ok(info) if info.is_dir() => Installation::Present,
        Ok(_) => Installation::Missing,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && fs::read_dir(common).is_ok()
                && fs::symlink_metadata(&path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Installation::Missing
        }
        Err(_) => Installation::Unavailable,
    }
}

/// Collect active jobs before filtering out incomplete installations.
pub fn scan_library(libraries: &[PathBuf]) -> LibraryScan {
    let mut games = Vec::new();
    let mut remaining = BTreeMap::new();
    let mut seen_app_ids = HashSet::new();
    let mut unverified = Vec::new();

    for library in libraries {
        let Ok(entries) = fs::read_dir(library.join(STEAM_APPS_DIR)) else {
            continue;
        };
        let mut file_names: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(MANIFEST_PREFIX) && name.ends_with(MANIFEST_SUFFIX))
            .collect();
        file_names.sort();

        let common = library.join(STEAM_APPS_DIR).join("common");
        for file_name in file_names {
            let path = library.join(STEAM_APPS_DIR).join(&file_name);
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut manifest) = parse_app_manifest(&content) else {
                continue;
            };
            if let Some(bytes) = manifest.active_remaining() {
                remaining.entry(manifest.app_id).or_insert(bytes);
            }
            if !manifest.is_fully_installed() || seen_app_ids.contains(&manifest.app_id) {
                continue;
            }
            let destination = match installation(&common, &manifest.install_dir) {
                Installation::Missing => continue,
                Installation::Present => {
                    seen_app_ids.insert(manifest.app_id);
                    &mut games
                }
                Installation::Unavailable => {
                    // Keep the title on an inaccessible volume, but mark its
                    // size unknown rather than charging unverified bytes.
                    manifest.size_on_disk = 0;
                    &mut unverified
                }
            };
            manifest.resolve_name();
            destination.push(InstalledGame {
                app_id: manifest.app_id,
                name: manifest.name,
                install_dir: manifest.install_dir,
                size_on_disk: manifest.size_on_disk,
                last_played: manifest.last_played,
                library: library.clone(),
                bytes_to_download: manifest.bytes_to_download,
                state_flags: manifest.state_flags,
                last_updated: manifest.last_updated,
            });
        }
    }

    // Fall back to Steam's last known record only if no verified copy exists.
    games.extend(
        unverified
            .into_iter()
            .filter(|game| seen_app_ids.insert(game.app_id)),
    );
    games.sort_by_key(|game| game.name.to_lowercase());
    LibraryScan { games, remaining }
}

/// Visits the string fields of the `"AppState"` object.
///
/// Nested objects (unknown to RustSteam) are skipped; the first key without
/// a string value ends the collection.
fn visit_app_state_fields(
    tokens: &[Token<'_>],
    mut field: impl FnMut(&str, &str),
) -> Result<(), ParseError> {
    let key_index = tokens
        .iter()
        .position(
            |token| matches!(token, Token::Str(key) if key.eq_ignore_ascii_case(APP_STATE_KEY)),
        )
        .ok_or(ParseError::MissingRootKey)?;

    let mut pos = key_index + 1;
    match tokens.get(pos) {
        Some(Token::OpenBrace) => pos += 1,
        Some(_) => {
            return Err(ParseError::InvalidEntry(
                "\"AppState\" must map to an object",
            ));
        }
        None => return Err(ParseError::MissingRootKey),
    }

    while let Some(token) = tokens.get(pos) {
        match token {
            Token::CloseBrace => break,
            Token::OpenBrace => skip_object(tokens, &mut pos),
            Token::Str(key) => {
                pos += 1;
                match tokens.get(pos) {
                    Some(Token::Str(value)) => {
                        field(key, value);
                        pos += 1;
                    }
                    Some(Token::OpenBrace) => skip_object(tokens, &mut pos),
                    _ => break,
                }
            }
        }
    }
    Ok(())
}

/// Skips a balanced object; `tokens[*pos]` must be the opening brace.
fn skip_object(tokens: &[Token<'_>], pos: &mut usize) {
    let mut depth = 0;
    while let Some(token) = tokens.get(*pos) {
        match token {
            Token::OpenBrace => depth += 1,
            Token::CloseBrace if depth == 1 => {
                *pos += 1;
                return;
            }
            Token::CloseBrace => depth -= 1,
            Token::Str(_) => {}
        }
        *pos += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{most_recent_game, parse_app_manifest, scan_installed_games, AppManifest};
    use crate::steam::library::ParseError;
    use std::fs;
    use std::path::Path;

    /// Builds the content of an `appmanifest_*.acf` file with the fields
    /// RustSteam reads.
    fn manifest_acf(app_id: u32, name: &str, state_flags: u32) -> String {
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app_id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{name}\"\n\t\"StateFlags\"\t\"{state_flags}\"\n\t\"SizeOnDisk\"\t\"1024\"\n}}\n"
        )
    }

    fn write_manifest(steam_apps: &Path, file_name: &str, content: &str) {
        fs::write(steam_apps.join(file_name), content).unwrap();
    }

    #[test]
    fn resolves_only_matching_placeholders_and_preserves_install_dir() {
        let mut game = parse_app_manifest(&manifest_acf(570, "appid_570", 4)).unwrap();
        game.install_dir = "dota 2 beta".into();
        game.resolve_name_with(|id| {
            assert_eq!(id, 570);
            Some("Dota 2".into())
        });
        assert_eq!(game.name, "Dota 2");
        assert_eq!(game.install_dir, "dota 2 beta");
        game.resolve_name_with(|_| panic!("real names must skip registry access"));
        game.name = "appid_123".into();
        game.resolve_name_with(|_| panic!("unrelated ID"));
    }

    #[test]
    fn resolves_names_without_registry_data() {
        let mut game = parse_app_manifest(&manifest_acf(1118200, "APPID_1118200", 4)).unwrap();
        game.install_dir = "People Playground".into();
        game.resolve_name_with(|_| None);
        assert_eq!(game.name, "People Playground");
        let mut gmod = parse_app_manifest(&manifest_acf(4000, "appid_4000", 4)).unwrap();
        gmod.resolve_name_with(|_| None);
        assert_eq!(gmod.name, "Garry's Mod");
    }

    #[test]
    fn parses_typical_manifest() {
        let acf = r#""AppState"
{
	"appid"		"440"
	"Universe"		"1"
	"name"		"Team Fortress 2"
	"installdir"	"Team Fortress 2"
	"StateFlags"	"6"
	"SizeOnDisk"	"48573243456"
	"LastPlayed"	"1765900000"
	"LastUpdated"	"1796211563"
	"BytesToDownload"	"0"
}"#;
        let manifest = parse_app_manifest(acf).unwrap();
        assert_eq!(
            manifest,
            AppManifest {
                app_id: 440,
                name: "Team Fortress 2".to_string(),
                install_dir: "Team Fortress 2".to_string(),
                size_on_disk: 48573243456,
                last_played: Some(1765900000),
                state_flags: 6,
                last_updated: 1796211563,
                bytes_to_download: 0,
                bytes_downloaded: 0,
            }
        );
        assert!(manifest.is_fully_installed());
    }

    #[test]
    fn escaped_unicode_duplicate_and_nested_fields_keep_their_meaning() {
        let acf = r#""AppState" {
            "appid" "12" "name" "old" "NAME" "Café \"冬\"\\\Ж\t"
            "installdir" "été" "nested" { "name" "ignored" "nested2" { "appid" "0" } }
        }"#;
        let game = parse_app_manifest(acf).unwrap();
        assert_eq!(game.name, "Café \"冬\"\\Ж\t");
        assert_eq!(game.install_dir, "été");
        assert_eq!(game.app_id, 12);
        // A malformed token is rejected even after the requested object.
        assert_eq!(
            parse_app_manifest(&format!("{acf} \"bad\\")),
            Err(ParseError::UnexpectedEof)
        );
    }

    #[test]
    fn parses_update_fields() {
        // A game mid-update: StateFlags keeps bit 4 but the byte counters
        // describe the current download job (total and received).
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"251570\"\n\t\"name\"\t\t\"Zero Sievert\"\n\t\"installdir\"\t\t\"Zero Sievert\"\n\t\"StateFlags\"\t\"6\"\n\t\"SizeOnDisk\"\t\"1024\"\n\t\"BytesToDownload\"\t\"4831838208\"\n\t\"BytesDownloaded\"\t\"1207959552\"\n}\n";
        let manifest = parse_app_manifest(acf).unwrap();
        assert_eq!(manifest.bytes_to_download, 4_831_838_208);
        assert_eq!(manifest.bytes_downloaded, 1_207_959_552);
        assert!(manifest.is_fully_installed());
    }

    #[test]
    fn missing_bytes_to_download_defaults_to_zero() {
        let manifest = parse_app_manifest(&manifest_acf(440, "Team Fortress 2", 4)).unwrap();
        assert_eq!(manifest.bytes_to_download, 0);
        assert_eq!(manifest.bytes_downloaded, 0);
    }

    #[test]
    fn rejects_manifest_without_name() {
        let acf = r#""AppState"
{
	"appid"		"440"
	"installdir"	"Team Fortress 2"
	"StateFlags"	"4"
}"#;
        assert_eq!(
            parse_app_manifest(acf),
            Err(ParseError::InvalidEntry("name"))
        );
    }

    #[test]
    fn stale_manifest_neither_counts_bytes_nor_masks_a_second_installation() {
        let root = std::env::temp_dir().join(format!("ruststeam-orphans-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let first = root.join("primary");
        let apps = first.join("steamapps");
        let common = apps.join("common");
        fs::create_dir_all(common.join("Still here")).unwrap();
        fs::write(common.join("File"), b"not a directory").unwrap();
        let stale = manifest_acf(223710, "Absent", 4).replace("1024", "4695601334");
        write_manifest(&apps, "appmanifest_223710.acf", &stale);
        write_manifest(
            &apps,
            "appmanifest_10.acf",
            &manifest_acf(10, "Still here", 6),
        );
        write_manifest(&apps, "appmanifest_11.acf", &manifest_acf(11, "File", 4));
        write_manifest(&apps, "appmanifest_12.acf", &manifest_acf(12, "..", 4));
        let active = manifest_acf(13, "Not yet here", 260)
            .replace('}', r#""BytesToDownload" "180" "BytesDownloaded" "50" }"#);
        write_manifest(&apps, "appmanifest_13.acf", &active);
        let scan = super::scan_library(std::slice::from_ref(&first));
        assert_eq!(scan.remaining.get(&13), Some(&130));
        assert_eq!(scan.games.len(), 1);
        assert_eq!(
            (scan.games[0].app_id, scan.games[0].size_on_disk),
            (10, 1024)
        );
        assert_eq!(
            fs::read_to_string(apps.join("appmanifest_223710.acf")).unwrap(),
            stale
        );

        let second = root.join("other");
        let apps = second.join("steamapps");
        fs::create_dir_all(apps.join("common/Available")).unwrap();
        write_manifest(
            &apps,
            "appmanifest_223710.acf",
            &manifest_acf(223710, "Available", 4),
        );
        let games = scan_installed_games(&[first, second.clone()]);
        assert_eq!(games.len(), 2);
        let live = games.iter().find(|g| g.app_id == 223710).unwrap();
        assert_eq!(live.library, second);
        assert_eq!(games.iter().map(|g| g.size_on_disk).sum::<u64>(), 2048);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unavailable_common_folder_keeps_the_record_but_cannot_shadow_a_verified_copy() {
        let root = std::env::temp_dir().join(format!("ruststeam-offline-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let live = root.join("online");
        let offline = root.join("offline");
        for library in [&offline, &live] {
            let apps = library.join("steamapps");
            fs::create_dir_all(&apps).unwrap();
            write_manifest(&apps, "appmanifest_10.acf", &manifest_acf(10, "Example", 4));
        }
        fs::create_dir_all(live.join("steamapps/common/Example")).unwrap();
        let fallback = scan_installed_games(std::slice::from_ref(&offline));
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].size_on_disk, 0);
        let games = scan_installed_games(&[offline, live.clone()]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].library, live);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scans_temporary_library() {
        let root = std::env::temp_dir().join("ruststeam-manifest-scan");
        let _ = fs::remove_dir_all(&root);
        let steam_apps = root.join("steamapps");
        fs::create_dir_all(steam_apps.join("common/Team Fortress 2")).unwrap();
        fs::create_dir_all(steam_apps.join("common/Counter-Strike 2")).unwrap();
        fs::create_dir_all(steam_apps.join("common/Dota 2")).unwrap();

        // Two fully installed games, written out of alphabetical order.
        write_manifest(
            &steam_apps,
            "appmanifest_440.acf",
            &manifest_acf(440, "Team Fortress 2", 4),
        );
        write_manifest(
            &steam_apps,
            "appmanifest_730.acf",
            &manifest_acf(730, "Counter-Strike 2", 4),
        );
        // Not fully installed: StateFlags without bit 4.
        write_manifest(
            &steam_apps,
            "appmanifest_570.acf",
            &manifest_acf(570, "Dota 2", 258),
        );
        // A broken file: truncated in the middle of the object.
        fs::write(
            steam_apps.join("appmanifest_99999.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"99999\"\n",
        )
        .unwrap();

        let mut games = scan_installed_games(std::slice::from_ref(&root));

        let found: Vec<(u32, &str, u64, u32, &Path)> = games
            .iter()
            .map(|game| {
                (
                    game.app_id,
                    game.name.as_str(),
                    game.size_on_disk,
                    game.state_flags,
                    game.library.as_path(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                (730, "Counter-Strike 2", 1024, 4, root.as_path()),
                (440, "Team Fortress 2", 1024, 4, root.as_path()),
            ]
        );

        assert!(most_recent_game(&[]).is_none());
        games[0].last_played = Some(0);
        assert!(most_recent_game(&games).is_none());
        games[0].last_played = Some(200);
        games[1].last_played = Some(100);
        assert_eq!(most_recent_game(&games), Some(&games[0]));
        games[1].last_played = Some(300);
        assert_eq!(most_recent_game(&games), Some(&games[1]));

        let _ = fs::remove_dir_all(&root);
    }
}
