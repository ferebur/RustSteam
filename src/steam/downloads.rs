//! Scanning of the games Steam is currently downloading.
//!
//! While a download is in progress Steam writes the received data into
//! `<library>\steamapps\downloading\<appid>\`. The presence and size of
//! those folders are the file-level signal available without attaching to
//! the running Steam client; the total size of the download is not known
//! from the file system, so only the bytes received so far are reported.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const STEAM_APPS_DIR: &str = "steamapps";
const DOWNLOADING_DIR: &str = "downloading";

/// A game Steam is currently downloading.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveDownload {
    /// Steam application id (the folder name under `downloading`).
    pub app_id: u32,
    /// Library the download goes to.
    pub library: PathBuf,
    /// Bytes received so far: the summed size of the files in the folder.
    pub downloaded_bytes: u64,
}

/// Scans the given library folders for active downloads.
///
/// For every library, looks at `<library>\steamapps\downloading\*`: each
/// subdirectory named with a numeric app id is one active download.
/// Unreadable libraries and folders, non-numeric names and non-directories
/// are skipped. Results are deduplicated by app id (the first occurrence
/// wins) and sorted by app id.
pub fn scan_active_downloads(libraries: &[PathBuf]) -> Vec<ActiveDownload> {
    let mut downloads = Vec::new();
    let mut seen_app_ids = HashSet::new();

    for library in libraries {
        let Ok(entries) = fs::read_dir(library.join(STEAM_APPS_DIR).join(DOWNLOADING_DIR)) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Ok(app_id) = name.parse::<u32>() else {
                continue;
            };
            if !seen_app_ids.insert(app_id) {
                continue;
            }
            downloads.push(ActiveDownload {
                app_id,
                library: library.clone(),
                downloaded_bytes: folder_size(&path),
            });
        }
    }

    downloads.sort_by_key(|download| download.app_id);
    downloads
}

/// Total size of all files under `dir`, in bytes.
///
/// Unreadable entries are skipped; subdirectories are walked recursively.
fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.filter_map(Result::ok) {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            total += folder_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::scan_active_downloads;
    use std::fs;
    use std::path::Path;

    /// Writes a file with `size` bytes into `dir`, creating it if needed.
    fn write_file(dir: &Path, name: &str, size: usize) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), vec![0u8; size]).unwrap();
    }

    #[test]
    fn scans_downloading_folders() {
        let root = std::env::temp_dir().join("ruststeam-downloads-scan");
        let _ = fs::remove_dir_all(&root);
        let downloading = root.join("steamapps").join("downloading");

        // Two active downloads; sizes are summed across subdirectories.
        write_file(&downloading.join("730"), "chunk0.tmp", 1_000);
        write_file(&downloading.join("730").join("sub"), "chunk1.tmp", 500);
        write_file(&downloading.join("440"), "chunk0.tmp", 2_000);
        // A stray file at the downloading level and a non-numeric folder:
        // both must be skipped.
        write_file(&downloading, "stray.tmp", 10);
        write_file(&downloading.join("not-a-number"), "chunk.tmp", 10);

        let found = scan_active_downloads(std::slice::from_ref(&root));

        let downloads: Vec<(u32, u64)> = found
            .iter()
            .map(|d| (d.app_id, d.downloaded_bytes))
            .collect();
        assert_eq!(downloads, vec![(440, 2_000), (730, 1_500)]);
        assert!(found.iter().all(|d| d.library == root));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_downloading_dir_is_empty() {
        let root = std::env::temp_dir().join("ruststeam-downloads-missing");
        let _ = fs::remove_dir_all(&root);
        // The library exists but has no `steamapps\downloading` folder.
        fs::create_dir_all(root.join("steamapps")).unwrap();

        assert!(scan_active_downloads(std::slice::from_ref(&root)).is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
