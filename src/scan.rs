//! Explicit, metadata-only discovery of local games. A match is a suggestion:
//! neither scanning nor accepting a suggestion starts any executable.
pub mod cache;

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub root: PathBuf,
    pub local: bool,
}

#[cfg(windows)]
pub fn drives() -> io::Result<Vec<Drive>> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    // SAFETY: GetLogicalDrives takes no pointers. Drive strings below are
    // NUL-terminated, end in a backslash and live for the entire sync call.
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| {
            let name = [letter as u16, 58, 92, 0];
            // SAFETY: see above. Avoid probing unknown and remote roots.
            let kind = unsafe { GetDriveTypeW(name.as_ptr()) };
            Drive {
                root: PathBuf::from(format!("{}:\\", letter as char)),
                local: matches!(kind, 2 | 3 | 5 | 6), // removable, fixed, optical, RAM
            }
        })
        .collect())
}

#[cfg(not(windows))]
pub fn drives() -> io::Result<Vec<Drive>> {
    Ok(Vec::new())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    size: u64,
    modified_ns: Option<i128>,
}

impl From<&Metadata> for Fingerprint {
    fn from(info: &Metadata) -> Self {
        Self {
            size: info.len(),
            modified_ns: info.modified().ok().map(|time| {
                match time.duration_since(SystemTime::UNIX_EPOCH) {
                    Ok(duration) => duration.as_nanos() as i128,
                    Err(error) => -(error.duration().as_nanos() as i128),
                }
            }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub title: String,
    pub path: PathBuf,
    pub evidence: String,
    pub bytes: u64,
    fingerprint: Fingerprint,
}

impl Candidate {
    /// Check the file again after the user has had time to inspect the list.
    /// Reject a changed drive, a redirected parent or an updated executable.
    pub fn verified_path(&self) -> io::Result<String> {
        let path = self.path.as_path();
        let root = path.ancestors().last().ok_or(io::ErrorKind::InvalidInput)?;
        if !drives()?.iter().any(|d| d.local && d.root == root) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.verify_under(root)?;
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    fn verify_under(&self, root: &Path) -> io::Result<()> {
        let relative = self
            .path
            .strip_prefix(root)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let mut path = root.to_path_buf();
        for part in relative.components() {
            if !matches!(part, std::path::Component::Normal(_)) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            path.push(part);
            let metadata = fs::symlink_metadata(&path)?;
            if redirected(&metadata)
                || (path == self.path
                    && (!metadata.is_file() || self.fingerprint != Fingerprint::from(&metadata)))
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Progress {
    pub directories: u64,
    pub skipped: u64,
    pub matches: usize,
}

#[derive(Debug, Default)]
pub struct Report {
    pub progress: Progress,
    pub games: Vec<Candidate>,
}

fn redirected(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions, symbolic links, offline files and recall-on-access cloud items.
        metadata.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn excluded_dir(name: &str) -> bool {
    name.starts_with(['.', '$'])
        || matches!(
            name,
            "windows" | "windows.old" | "windowsapps" | "system volume information"
            | "recovery" | "msocache" | "programdata" | "perflogs" | "config.msi"
            | "winsxs" | "node_modules" | "__pycache__" | "cache" | "gpucache" | "temp"
            | "crashdumps" | "_commonredist" | "redist" | "redistributables"
            | "directx" | "easyanticheat" | "battleye" | "prereq" | "installer"
            // Steam's normal manifest scan handles its managed folders.
            | "steamapps" | "userdata" | "steamwebhelper" | "webcache" | "logs"
        )
}

// A previous NTFS benchmark left paired .exe/.pck placeholders on disk.
// Recognize the harness, not "Fixture", ".pck", "target" or an EXE size.
// Check only direct children of the already validated directory/ancestors.
fn scan_benchmark(dir: &Path) -> bool {
    if !dir.ends_with("target/qa/scan-proof") {
        return false;
    }
    let Some(project) = dir.ancestors().nth(3) else {
        return false;
    };
    [dir.join("proof.rs"), project.join("Cargo.toml")]
        .iter()
        .all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !redirected(&m)))
}

fn likely_executable(stem: &str) -> bool {
    !stem.is_empty()
        && ![
            "unins",
            "setup",
            "install",
            "redist",
            "vcredist",
            "vc_redist",
            "dxsetup",
            "crash",
            "unitycrash",
            "unitybug",
            "report",
            "updat",
            "patcher",
            "helper",
            "ue4prereq",
            "easyanticheat",
            "start_protected_game",
            "dotnet",
            "python",
            "dxwebsetup",
            "support",
            "eac_launcher",
            "gamebar",
            "bootstrapper",
            "prerequisite",
            "configurator",
            "7z",
        ]
        .iter()
        .any(|prefix| stem.starts_with(prefix))
        && ![
            "crashreport",
            "crashhandler",
            "uninstall",
            "_setup",
            "-setup",
            "updater",
            "webhelper",
            "benchmark",
            "anticheat",
            "redist",
            "installer",
            "_helper",
            "-helper",
            "editor",
        ]
        .iter()
        .any(|word| stem.contains(word))
        && !stem.ends_with("_be")
        && (!stem.ends_with("server") || stem.ends_with("observer"))
        && !matches!(
            stem,
            "launcher"
                | "launch"
                | "settings"
                | "config"
                | "steam"
                | "epicgameslauncher"
                | "galaxyclient"
                | "unrealcefsubprocess"
                | "unityplayer"
        )
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn game_title(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if stem.eq_ignore_ascii_case("game") {
        path.parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        stem.trim_end_matches("-Win64-Shipping")
            .trim_end_matches("-Win32-Shipping")
            .to_owned()
    }
}

#[derive(Default)]
struct Markers {
    unity: HashSet<String>,
    godot: HashSet<String>,
    gog: bool,
    epic: bool,
    renpy: bool,
    game: bool,
    game_maker: bool,
    monogame: bool,
    rpg_config: bool,
    rpg_archive: bool,
    nw: bool,
    www: bool,
    unreal: bool,
    steam: bool,
}

impl Markers {
    fn observe(&mut self, name: &str, directory: bool) {
        if directory {
            match name {
                ".egstore" => self.epic = true,
                "renpy" => self.renpy = true,
                "game" => self.game = true,
                "www" => self.www = true,
                "engine" => self.unreal = true,
                _ => {
                    if let Some(stem) = name.strip_suffix("_data") {
                        self.unity.insert(stem.to_owned());
                    }
                }
            }
        } else {
            match name {
                "data.win" => self.game_maker = true,
                "monogame.framework.dll" | "fna.dll" => self.monogame = true,
                "game.ini" => self.rpg_config = true,
                "game.rgssad" | "game.rgss2a" | "game.rgss3a" => self.rpg_archive = true,
                "nw.dll" => self.nw = true,
                "steam_api.dll" | "steam_api64.dll" => self.steam = true,
                _ if name.starts_with("goggame-") && name.ends_with(".info") => self.gog = true,
                _ => {
                    if let Some(stem) = name.strip_suffix(".pck") {
                        self.godot.insert(stem.to_owned());
                    }
                }
            }
        }
    }

    fn identify(&self, stem: &str, dir: &Path, single: bool) -> Option<(u8, &'static str)> {
        let folder = dir.file_name()?.to_str()?.to_lowercase();
        let same = stem == folder;
        if self.unity.contains(stem) {
            Some((10, "Unity"))
        } else if self.godot.contains(stem) {
            Some((10, "Godot"))
        } else if stem.ends_with("-win64-shipping") || stem.ends_with("-win32-shipping") {
            Some((9, "Unreal Engine"))
        } else if self.renpy && self.game && !stem.ends_with("-32") {
            Some((8, "Ren’Py"))
        } else if self.monogame && (single || same) {
            Some((8, "MonoGame / FNA"))
        } else if (self.nw && self.www || self.rpg_config && self.rpg_archive) && stem == "game" {
            Some((8, "RPG Maker"))
        } else if self.game_maker {
            Some((7, "GameMaker"))
        } else if self.unreal && (single || same) {
            Some((7, "Unreal Engine"))
        } else if self.gog {
            Some((6, "GOG"))
        } else if self.epic {
            Some((6, "Epic Games"))
        } else if self.steam && (single || same) {
            Some((5, "Steamworks"))
        } else if same
            && dir.parent()?.file_name()?.to_str().is_some_and(|s| {
                matches!(
                    s.to_lowercase().as_str(),
                    "games" | "игры" | "my games" | "gog games" | "epic games" | "xboxgames"
                )
            })
        {
            Some((2, "Папка игры"))
        } else {
            None
        }
    }
}

/// Only accept a currently attached local drive, even if selection is stale.
pub fn scan_drive(
    root: &Path,
    known: &[PathBuf],
    cancelled: &AtomicBool,
    notify: impl FnMut(Progress),
) -> io::Result<Report> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !root.is_absolute() || root.parent().is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    scan_local_folder(root, known, cancelled, notify)
}

/// A caller may limit the scan to an explicitly chosen subtree. Check every
/// ancestor before descending, including when the selection is a test fixture.
pub fn scan_local_folder(
    folder: &Path,
    known: &[PathBuf],
    cancelled: &AtomicBool,
    notify: impl FnMut(Progress),
) -> io::Result<Report> {
    let root = folder
        .ancestors()
        .last()
        .ok_or(io::ErrorKind::InvalidInput)?;
    if !folder.is_absolute() || !drives()?.iter().any(|d| d.local && d.root == root) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut current = root.to_owned();
    for component in folder
        .strip_prefix(root)
        .map_err(|_| io::ErrorKind::InvalidInput)?
        .components()
    {
        if !matches!(component, std::path::Component::Normal(_)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        current.push(component);
        if redirected(&fs::symlink_metadata(&current)?) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    scan_tree(folder, known, cancelled, notify)
}

fn scan_tree(
    root: &Path,
    known: &[PathBuf],
    cancelled: &AtomicBool,
    notify: impl FnMut(Progress),
) -> io::Result<Report> {
    if !root.is_absolute() || redirected(&fs::symlink_metadata(root)?) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut search = Search {
        known: known.iter().map(|p| path_key(p)).collect(),
        cancelled,
        notify,
        updated: Instant::now(),
        report: Report::default(),
    };
    search.visit(root, 0)?;
    search.check_cancel()?;
    // Filter only after sizing nested installations. An already added subgame
    // still owns its files and must not inflate its parent's storage segment.
    search
        .report
        .games
        .retain(|game| !search.known.contains(&path_key(&game.path)));
    search.report.progress.matches = search.report.games.len();
    search
        .report
        .games
        .sort_by_cached_key(|game| game.title.to_lowercase());
    Ok(search.report)
}

struct Search<'a, F> {
    known: HashSet<String>,
    cancelled: &'a AtomicBool,
    notify: F,
    updated: Instant,
    report: Report,
}

impl<F: FnMut(Progress)> Search<'_, F> {
    fn check_cancel(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    }

    // A single depth-first pass counts logical bytes, without reopening
    // executables or retaining a catalogue of unrelated user files.
    fn visit(&mut self, dir: &Path, depth: u8) -> io::Result<u64> {
        self.check_cancel()?;
        if depth >= 64 {
            self.report.progress.skipped += 1;
            return Ok(0);
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if depth == 0 => return Err(e),
            Err(_) => {
                self.report.progress.skipped += 1;
                return Ok(0);
            }
        };
        self.report.progress.directories += 1;
        if self.updated.elapsed() >= Duration::from_millis(175) {
            (self.notify)(self.report.progress);
            self.updated = Instant::now();
        }

        let mut bytes = 0u64;
        let mut children = Vec::new();
        let benchmark = scan_benchmark(dir);
        let mut markers = Markers::default();
        let mut executables = Vec::new();
        for entry in entries {
            self.check_cancel()?;
            let Ok((entry, info)) = entry.and_then(|e| e.metadata().map(|meta| (e, meta))) else {
                self.report.progress.skipped += 1;
                continue;
            };
            if redirected(&info) {
                self.report.progress.skipped += 1;
                continue;
            }
            if info.is_file() {
                bytes = bytes.saturating_add(info.len());
            }
            let Ok(name) = entry.file_name().into_string() else {
                self.report.progress.skipped += 1;
                continue;
            };
            let lower = name.to_lowercase();
            markers.observe(&lower, info.is_dir());
            if info.is_dir() {
                if benchmark && matches!(lower.as_str(), "synthetic" | "outside") {
                    self.report.progress.skipped += 1;
                } else if !excluded_dir(&lower) {
                    children.push(entry.path());
                }
            } else if info.is_file() && info.len() > 0 {
                if let Some(stem) = lower.strip_suffix(".exe").filter(|s| likely_executable(s)) {
                    executables.push((stem.to_owned(), entry.path(), Fingerprint::from(&info)));
                }
            }
        }

        // Prefer an exact engine pair and an EXE matching the installation
        // folder. Fall back to one likely launcher per directory.
        let one = executables.len() == 1;
        let choice = executables
            .into_iter()
            .filter_map(|(stem, path, fingerprint)| {
                let (confidence, evidence) = markers.identify(&stem, dir, one)?;
                let exact = dir.file_name()?.to_str()?.to_lowercase() == stem;
                let priority = (confidence, exact, fingerprint.size, std::cmp::Reverse(stem));
                Some((priority, path, evidence, fingerprint))
            })
            .max_by(|a, b| a.0.cmp(&b.0));
        let before = self.report.games.len();
        for child in children {
            self.check_cancel()?;
            // A directory might be replaced with a junction while queued.
            if !fs::symlink_metadata(&child).is_ok_and(|m| m.is_dir() && !redirected(&m)) {
                self.report.progress.skipped += 1;
                continue;
            }
            bytes = bytes.saturating_add(self.visit(&child, depth + 1)?);
        }

        if let Some((_, path, evidence, fingerprint)) = choice {
            let nested = &self.report.games[before..];
            if markers.unreal && nested.iter().all(|g| g.evidence == "Unreal Engine") {
                // Keep the packaged launcher, not another copy in Binaries/Win64.
                self.report.progress.matches -= nested
                    .iter()
                    .filter(|game| !self.known.contains(&path_key(&game.path)))
                    .count();
                self.report.games.truncate(before);
            }
            if !self.known.contains(&path_key(&path)) {
                self.report.progress.matches += 1;
            }
            // Individually detected subgames have their own segments.
            let own_bytes = self.report.games[before..]
                .iter()
                .fold(bytes, |sum, g| sum.saturating_sub(g.bytes));
            self.report.games.push(Candidate {
                title: game_title(&path),
                path,
                evidence: evidence.to_owned(),
                bytes: own_bytes,
                fingerprint,
            });
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("ruststeam-scan-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn add(&self, files: &[&str]) {
            for name in files {
                let path = self.0.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"synthetic data only").unwrap();
            }
        }

        fn scan(&self, known: &[PathBuf]) -> Report {
            scan_tree(&self.0, known, &AtomicBool::new(false), |_| {}).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn local_engines_and_distinct_stores_are_detected_without_running_anything() {
        let f = Fixture::new("engines");
        f.add(&[
            "Игры/Север/Север.EXE",
            "Игры/Север/север_Data/level0",
            "Игры/Север/UnityCrashHandler64.exe",
            "Other/Aurora.exe",
            "Other/Aurora.pck",
            "Offline/Game.exe",
            "Offline/data.win",
            "Launch/Quest.exe",
            "Launch/goggame-1.info",
            "Launch/unins000.exe",
            "Another/Sky.exe",
            "Another/.egstore/tag",
            "Ship/Star.exe",
            "Ship/Engine/info",
            "Ship/Star/Binaries/Win64/Star-Win64-Shipping.exe",
            "OtherBuild/Binaries/Win64/Silver-Win64-Shipping.exe",
            "Story/Story.exe",
            "Story/renpy/base",
            "Story/game/start",
            "Games/Portable/Portable.exe",
            "Custom/Spirit.exe",
            "Custom/steam_api64.dll",
        ]);
        let report = f.scan(&[]);
        let titles = report
            .games
            .iter()
            .map(|g| g.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            titles,
            [
                "Aurora",
                "Offline",
                "Portable",
                "Quest",
                "Silver",
                "Sky",
                "Spirit",
                "Star",
                "Story",
                "Север"
            ]
        );
        let north = report.games.last().unwrap();
        assert_eq!(north.evidence, "Unity");
        assert_eq!(north.bytes, 3 * b"synthetic data only".len() as u64);
        assert!(north.verify_under(&f.0).is_ok());
        fs::write(&north.path, b"changed").unwrap();
        assert!(north.verify_under(&f.0).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn saved_discoveries_survive_restart_and_exclude_imported_changed_and_missing_games() {
        let f = Fixture::new("cached");
        f.add(&[
            "Игры/Север/Север.exe",
            "Игры/Север/Север_Data/data",
            "Игры/Восток/Game.exe",
            "Игры/Восток/data.win",
            "Игры/Запад/Запад.exe",
            "Игры/Юг/Юг.exe",
        ]);
        let profile = f.0.join("profile.txt");
        let games = f.scan(&[]).games;
        assert_eq!(games.len(), 4);
        cache::save(&profile, &f.0, &games).unwrap();
        assert!(!profile.exists(), "no automatic library entries");
        let restored = cache::load(&profile, &f.0, &[]).unwrap();
        assert_eq!(restored.len(), games.len());
        for (before, after) in games.iter().zip(&restored) {
            assert_eq!(before.path, after.path);
            assert_eq!(before.title, after.title);
            assert_eq!(before.evidence, after.evidence);
            assert_eq!(before.bytes, after.bytes);
            assert_eq!(after.verified_path().unwrap(), after.path.to_str().unwrap());
        }
        fs::write(f.0.join("Игры/Запад/Запад.exe"), "changed").unwrap();
        fs::remove_file(f.0.join("Игры/Юг/Юг.exe")).unwrap();
        let known = [f.0.join("Игры/Север/север.EXE")];
        let pending = cache::load(&profile, &f.0, &known).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].title, "Восток");
        cache::save(&profile, &f.0, &[]).unwrap();
        assert!(cache::load(&profile, &f.0, &[]).unwrap().is_empty());
    }

    #[test]
    fn ignores_lone_tools_managed_folders_known_paths_and_zero_length_files() {
        let f = Fixture::new("negative");
        f.add(&[
            "Program/Tool.exe",
            "Program/README.txt",
            "Installer/Setup.exe",
            "Installer/Setup_Data/f",
            "x/steamapps/common/Game/Game.exe",
            "x/steamapps/common/Game/Game_Data/test",
            "Utilities/uninstall.exe",
            "Utilities/setup.exe",
            "Utilities/CrashReportClient.exe",
            "Utilities/Helper.exe",
            "Utilities/steam_api.dll",
            "Windows/System32/Sample.exe",
            "Windows/System32/Sample.pck",
            "Library/Fog.exe",
            "Library/Fog.pck",
            "Empty/Empty.pck",
        ]);
        fs::write(f.0.join("Empty/Empty.exe"), []).unwrap();
        assert_eq!(f.scan(&[]).games.len(), 1);
        assert!(f.scan(&[f.0.join("library/FOG.EXE")]).games.is_empty());
    }

    #[test]
    fn ignore_our_disk_benchmark_without_blacklisting_godot_games() {
        let f = Fixture::new("benchmark");
        f.add(&[
            "repo/Cargo.toml",
            "repo/src/scan.rs",
            "repo/ui/storage.slint",
            "Other/Cargo.toml",
            "repo/target/qa/scan-proof/proof.rs",
            "repo/target/qa/scan-proof/outside/External.exe",
            "repo/target/qa/scan-proof/outside/External.pck",
            "repo/target/qa/scan-proof/Playable/Playable.exe",
            "repo/target/qa/scan-proof/Playable/Playable.pck",
            "Games/Fixture000/Fixture000.exe",
            "Games/Fixture000/Fixture000.pck",
            "Other/target/qa/scan-proof/outside/External.exe",
            "Other/target/qa/scan-proof/outside/External.pck",
            "Other/target/qa/scan-proof/synthetic/Normal.exe",
            "Other/target/qa/scan-proof/synthetic/Normal.pck",
        ]);
        for i in 0..240 {
            let stem = format!("repo/target/qa/scan-proof/synthetic/Fixture{i:03}/Fixture{i:03}");
            f.add(&[&format!("{stem}.exe"), &format!("{stem}.pck")]);
        }
        let report = f.scan(&[]);
        let titles: Vec<_> = report.games.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(report.progress.matches, 4);
        assert_eq!(titles, ["External", "Fixture000", "Normal", "Playable"]);
        assert!(report.games.iter().all(|g| g.evidence == "Godot"));
        assert!(report.games[0].path.starts_with(f.0.join("Other")));
        assert!(report.games[1].path.starts_with(f.0.join("Games")));
        assert!(f
            .0
            .join("repo/target/qa/scan-proof/outside/External.exe")
            .is_file());
    }

    #[test]
    fn no_relative_or_arbitrary_folder_can_be_submitted_as_a_drive() {
        let cancelled = AtomicBool::new(false);
        for root in [
            Path::new(".."),
            Path::new(r"\\network\share"),
            &std::env::temp_dir(),
        ] {
            assert!(scan_drive(root, &[], &cancelled, |_| {}).is_err());
        }
    }

    #[test]
    fn cancelling_from_progress_stops_before_a_partial_result_can_be_accepted() {
        let f = Fixture::new("cancel");
        f.add(&["One/Game.exe", "One/data.win", "Two/Two.pck", "Two/Two.exe"]);
        let cancelled = AtomicBool::new(false);
        let mut search = Search {
            known: HashSet::new(),
            cancelled: &cancelled,
            notify: |_| cancelled.store(true, Ordering::Relaxed),
            updated: Instant::now() - Duration::from_secs(1),
            report: Report::default(),
        };
        assert_eq!(
            search.visit(&f.0, 0).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(search.report.games.is_empty());
        assert_eq!(f.scan(&[]).games.len(), 2);
    }

    #[test]
    fn nested_games_do_not_double_charge_disk_usage_or_suppress_observer() {
        let f = Fixture::new("nested");
        f.add(&[
            "Box/Base.exe",
            "Box/data.win",
            "Box/Extra/Observer.exe",
            "Box/Extra/Observer.pck",
            "Box/Server/DedicatedServer.exe",
            "Box/Server/DedicatedServer.pck",
        ]);
        let report = f.scan(&[]);
        assert_eq!(report.games.len(), 2);
        assert_eq!(report.games[1].title, "Observer");
        let rescan = f.scan(std::slice::from_ref(&report.games[1].path));
        assert_eq!(rescan.progress.matches, 1);
        assert_eq!(rescan.games[0].bytes, report.games[0].bytes);
        assert_eq!(
            report.games.iter().map(|g| g.bytes).sum::<u64>(),
            6 * b"synthetic data only".len() as u64
        );
    }

    #[test]
    fn rpg_and_framework_signals_need_an_eligible_executable() {
        let f = Fixture::new("frameworks");
        f.add(&[
            "Card/Card.exe",
            "Card/FNA.dll",
            "Castle/Game.exe",
            "Castle/Game.ini",
            "Castle/Game.rgss3a",
            "Unknown/Game.exe",
            "Unknown/Game.ini",
            "Broken/Installer.exe",
            "Broken/Monogame.Framework.dll",
            "Village/Game.exe",
            "Village/nw.dll",
            "Village/www/data",
        ]);
        let games = f.scan(&[]).games;
        let names: Vec<_> = games.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(names, ["Card", "Castle", "Village"]);
    }

    #[test]
    fn disappearing_subdirectory_is_counted_but_does_not_abort_the_scan() {
        let f = Fixture::new("disappeared");
        let mut search = Search {
            known: HashSet::new(),
            cancelled: &AtomicBool::new(false),
            notify: |_| {},
            updated: Instant::now(),
            report: Report::default(),
        };
        assert_eq!(search.visit(&f.0.join("Gone"), 1).unwrap(), 0);
        assert_eq!(search.report.progress.skipped, 1);
        assert!(search.report.games.is_empty());
    }

    #[test]
    fn missing_or_empty_root_and_depth_limit_are_handled() {
        let f = Fixture::new("empty");
        assert!(f.scan(&[]).games.is_empty());
        assert!(scan_tree(&f.0.join("missing"), &[], &AtomicBool::new(false), |_| {}).is_err());
        f.add(&[
            &format!("{}Lonely.exe", "d/".repeat(66)),
            &format!("{}Lonely.pck", "d/".repeat(66)),
        ]);
        let report = f.scan(&[]);
        assert!(report.games.is_empty());
        assert_eq!(report.progress.skipped, 1);
    }
}
