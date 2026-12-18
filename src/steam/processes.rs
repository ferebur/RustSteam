//! Detection of running game processes via the Windows process snapshot.
//!
//! [`running_process_image_paths`] takes a Toolhelp snapshot of all processes
//! and resolves each one's full executable path with
//! `QueryFullProcessImageNameW`. The result is matched against the game
//! install directories by [`is_game_running`] and [`path_is_within_dir`],
//! which are unit-tested against real directories in the system temp dir
//! (no WinAPI involved).
//!
//! All unsafe WinAPI code lives in this module; process handles are owned by
//! `windows::core::Owned` so they are always closed via `CloseHandle`. On
//! non-Windows platforms [`running_process_image_paths`] returns an empty
//! vector and no game is ever reported as running.

use std::path::{Path, PathBuf};

/// Collects the full executable paths of all running processes.
///
/// Failures are skipped silently: a process we cannot open or query is simply
/// absent from the result. Never returns an error — a failed snapshot yields
/// an empty vector, which the caller treats as "nothing is running".
pub fn running_process_image_paths() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        windows_process_image_paths()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Whether the game installed at `library\steamapps\common\<install_dir>` is
/// currently running, given the executable paths collected by
/// [`running_process_image_paths`].
pub fn is_game_running(library: &Path, install_dir: &str, running_paths: &[PathBuf]) -> bool {
    let game_dir = library.join("steamapps").join("common").join(install_dir);
    running_paths
        .iter()
        .any(|path| path_is_within_dir(path, &game_dir))
}

/// Whether `path` lies directly inside or below `dir`.
///
/// The comparison is case-insensitive (Windows file system semantics) and
/// checks a path-component boundary, so `Game` does not match `Game2`.
/// Relative or component-wise-incomparable paths never match.
pub fn path_is_within_dir(path: &Path, dir: &Path) -> bool {
    let Ok(path) = path.canonicalize() else {
        return false;
    };
    let Ok(dir) = dir.canonicalize() else {
        return false;
    };
    // Component-wise comparison: whole components, so a longer name like
    // `Game2` never matches the directory `Game`.
    let mut path_parts = path.components();
    for dir_part in dir.components() {
        if path_parts.next() != Some(dir_part) {
            return false;
        }
    }
    // Every directory component matched; the path may continue below it.
    true
}

#[cfg(windows)]
fn windows_process_image_paths() -> Vec<PathBuf> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: every handle obtained below is wrapped in `Owned`, whose Drop
    // closes it; `PROCESSENTRY32W::default()` is a valid zeroed struct and
    // its `dwSize` is set before the first snapshot call as the API requires.
    unsafe {
        // SAFETY: the snapshot takes no caller-owned resources.
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        // Take ownership so the snapshot handle is closed on every exit path.
        let snapshot = windows::core::Owned::new(snapshot);

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        // SAFETY: `entry` is properly sized and the snapshot handle is valid.
        if Process32FirstW(*snapshot, &mut entry).is_err() {
            return Vec::new();
        }

        let mut paths = Vec::new();
        loop {
            // SAFETY: same buffer invariants as above.
            let pid = entry.th32ProcessID;
            // SAFETY: limited-info access is enough for the image name query.
            if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let process = windows::core::Owned::new(process);
                let mut buffer = [0u16; 1024];
                let mut length = buffer.len() as u32;
                // SAFETY: the buffer outlives the call and `length` is its size.
                if QueryFullProcessImageNameW(
                    *process,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(buffer.as_mut_ptr()),
                    &mut length,
                )
                .is_ok()
                {
                    let name = String::from_utf16_lossy(&buffer[..length as usize]);
                    paths.push(PathBuf::from(name));
                }
            }
            // SAFETY: same buffer invariants as above.
            if Process32NextW(*snapshot, &mut entry).is_err() {
                break;
            }
        }
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::{is_game_running, path_is_within_dir};
    use std::path::PathBuf;

    /// A throwaway directory tree in the system temp dir. The comparison
    /// helpers canonicalize their inputs, so tests need paths that actually
    /// exist on disk. Everything created is removed on drop.
    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir()
                .join(format!("ruststeam-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&root).expect("create fixture root");
            Self { root }
        }

        /// Creates a directory below the fixture root and returns its path.
        fn dir(&self, relative: &str) -> PathBuf {
            let path = self.root.join(relative);
            std::fs::create_dir_all(&path).expect("create fixture dir");
            path
        }

        /// Creates an (empty) file below the fixture root, including parents,
        /// and returns its path.
        fn file(&self, relative: &str) -> PathBuf {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create fixture parent");
            }
            std::fs::write(&path, b"").expect("write fixture file");
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn matches_direct_children_and_deeper_paths() {
        let fixture = Fixture::new("children");
        let dir = fixture.dir("steamapps/common/Team Fortress 2");
        let direct = fixture.file("steamapps/common/Team Fortress 2/tf_win64.exe");
        let nested = fixture.file("steamapps/common/Team Fortress 2/bin/tf_win64.exe");
        assert!(path_is_within_dir(&direct, &dir));
        assert!(path_is_within_dir(&nested, &dir));
    }

    #[test]
    fn does_not_match_siblings_or_lookalikes() {
        let fixture = Fixture::new("siblings");
        let dir = fixture.dir("steamapps/common/Game");
        // A different directory whose name starts with the same text.
        let lookalike_exe = fixture.file("steamapps/common/Game2/game.exe");
        assert!(!path_is_within_dir(&lookalike_exe, &dir));
        // The parent directory itself is not "within".
        let parent = fixture.dir("steamapps/common");
        assert!(!path_is_within_dir(&parent, &dir));
        // An unrelated directory.
        let unrelated = fixture.file("Windows/System32/notepad.exe");
        assert!(!path_is_within_dir(&unrelated, &dir));
    }

    #[test]
    fn game_running_requires_executable_inside_install_dir() {
        let fixture = Fixture::new("running");
        let library = fixture.dir("SteamLibrary");
        let running = vec![
            fixture.file("System32/notepad.exe"),
            fixture.file("SteamLibrary/steamapps/common/Dota 2/dota2.exe"),
        ];
        assert!(is_game_running(&library, "Dota 2", &running));
        assert!(!is_game_running(&library, "Dota 2 beta", &running));
        assert!(!is_game_running(&library, "Team Fortress 2", &running));
    }
}
