//! Scanning of the games Steam is currently downloading.
//!
//! A download's state lives in the appmanifest, not in the file system: the
//! `StateFlags` update bits (started / running / paused) mark a job that is
//! actually in progress, and the byte counters describe it — `BytesToDownload`
//! is the total size of the job, `BytesDownloaded` is what has been received
//! so far. The `steamapps\downloading` folder is only a staging area and can
//! linger after a job is cancelled, so folder presence is not used as the
//! signal.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use crate::steam::manifest::parse_app_manifest;

const STEAM_APPS_DIR: &str = "steamapps";
const MANIFEST_PREFIX: &str = "appmanifest_";
const MANIFEST_SUFFIX: &str = ".acf";
/// Bits in `StateFlags` for the stages of an in-progress update
/// (start, running, paused).
const STATE_FLAGS_UPDATE_IN_PROGRESS: u32 = 256 | 512 | 1024;

/// A game Steam is currently downloading.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveDownload {
    /// Steam application id.
    pub app_id: u32,
    /// Display name from the manifest.
    pub name: String,
    /// Library the download goes to.
    pub library: PathBuf,
    /// Bytes received so far (`BytesDownloaded`).
    pub downloaded_bytes: u64,
    /// Total size of the download job (`BytesToDownload`).
    pub total_bytes: u64,
}

/// Scans the given library folders for active downloads.
///
/// For every library, reads `<library>\steamapps\appmanifest_*.acf` and keeps
/// the games whose `StateFlags` has an update-in-progress bit (started,
/// running or paused) and whose download job has a known size. A game with
/// only "update required" (bit 2) is queued, not downloading, and is skipped.
/// Unreadable and broken manifests are skipped. Results are deduplicated by
/// app id (the first occurrence wins) and sorted by app id.
pub fn scan_active_downloads(libraries: &[PathBuf]) -> Vec<ActiveDownload> {
    scan_download_queue(libraries, None).active
}

#[derive(Default, Debug)]
pub struct DownloadQueue {
    pub active: Vec<ActiveDownload>,
    pub waiting: Vec<PendingUpdate>,
}

#[derive(Debug)]
pub struct PendingUpdate {
    pub app_id: u32,
    pub name: String,
}

impl DownloadQueue {
    pub fn remaining(&self) -> u64 {
        self.active.iter().fold(0u64, |sum, job| {
            sum.saturating_add(job.total_bytes.saturating_sub(job.downloaded_bytes))
        })
    }
}

/// Read active jobs and installed games waiting for an update in one pass.
/// File sizes alone never indicate whether a job is queued or active.
pub fn scan_download_queue(libraries: &[PathBuf], running: Option<u32>) -> DownloadQueue {
    let mut queue = DownloadQueue::default();
    let mut seen_app_ids = HashSet::new();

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

        for file_name in file_names {
            let path = library.join(STEAM_APPS_DIR).join(&file_name);
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(manifest) = parse_app_manifest(&content) else {
                continue;
            };
            let waiting =
                super::status::waiting_for_update(manifest.app_id, manifest.state_flags, running);
            let active = manifest.state_flags & STATE_FLAGS_UPDATE_IN_PROGRESS != 0
                && manifest.bytes_to_download > 0;
            if !(waiting || active) || !seen_app_ids.insert(manifest.app_id) {
                continue;
            }
            if waiting {
                queue.waiting.push(PendingUpdate {
                    app_id: manifest.app_id,
                    name: manifest.name,
                });
                continue;
            }
            queue.active.push(ActiveDownload {
                app_id: manifest.app_id,
                name: manifest.name,
                library: library.clone(),
                downloaded_bytes: manifest.bytes_downloaded,
                total_bytes: manifest.bytes_to_download,
            });
        }
    }

    queue.active.sort_by_key(|download| download.app_id);
    queue
        .waiting
        .sort_by_cached_key(|game| game.name.to_lowercase());
    queue
}

#[cfg(test)]
mod tests {
    use super::scan_active_downloads;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// Writes a manifest with the download fields into `steam_apps`,
    /// creating the directory when needed.
    fn write_manifest(
        steam_apps: &Path,
        app_id: u32,
        name: &str,
        state_flags: u32,
        downloaded: u64,
        total: u64,
    ) {
        fs::create_dir_all(steam_apps).unwrap();
        let content = format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{app_id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{name}\"\n\t\"StateFlags\"\t\"{state_flags}\"\n\t\"BytesToDownload\"\t\"{total}\"\n\t\"BytesDownloaded\"\t\"{downloaded}\"\n}}\n"
        );
        fs::write(
            steam_apps.join(format!("appmanifest_{app_id}.acf")),
            content,
        )
        .unwrap();
    }

    /// A fresh temporary library root, wiped first so repeated runs never see
    /// stale state.
    fn temp_library(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("ruststeam-downloads-{tag}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn scans_manifests_of_active_downloads() {
        let root = temp_library("scan");
        let steam_apps = root.join("steamapps");

        // Started (1024 | 2) and paused (512 | 2) jobs are active downloads.
        write_manifest(&steam_apps, 730, "Counter-Strike 2", 1026, 250, 1_000);
        write_manifest(&steam_apps, 440, "Team Fortress 2", 514, 2_000, 4_000);
        // Fully installed with leftover byte counters: not a download.
        write_manifest(&steam_apps, 570, "Dota 2", 4, 500, 500);
        // Update required but not started yet: not a download either.
        write_manifest(&steam_apps, 240, "Counter-Strike: Source", 6, 0, 500);
        // A broken manifest is skipped.
        fs::write(
            steam_apps.join("appmanifest_99999.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"99999\"\n",
        )
        .unwrap();

        let found = scan_active_downloads(std::slice::from_ref(&root));

        let downloads: Vec<(u32, &str, u64, u64)> = found
            .iter()
            .map(|download| {
                (
                    download.app_id,
                    download.name.as_str(),
                    download.downloaded_bytes,
                    download.total_bytes,
                )
            })
            .collect();
        assert_eq!(
            downloads,
            vec![
                (440, "Team Fortress 2", 2_000, 4_000),
                (730, "Counter-Strike 2", 250, 1_000),
            ]
        );
        assert!(found.iter().all(|download| download.library == root));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn separates_waiting_updates_and_clamps_each_remainder() {
        let root = temp_library("queue");
        let apps = root.join("steamapps");
        write_manifest(&apps, 10, "Active", 1026, 250, 1_000);
        write_manifest(&apps, 11, "Finished", 514, 1_001, 1_000);
        write_manifest(&apps, 12, "Pending", 6, 0, 0);
        write_manifest(&apps, 13, "Running", 6, 0, 100);
        write_manifest(&apps, 14, "Not installed", 2, 0, 100);
        let queue = super::scan_download_queue(std::slice::from_ref(&root), Some(13));
        assert_eq!(queue.remaining(), 750);
        assert_eq!(queue.active.len(), 2);
        assert_eq!(queue.waiting.len(), 1);
        assert_eq!(queue.waiting[0].app_id, 12);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_steamapps_dir_is_empty() {
        let root = temp_library("missing");
        // The library exists but has no `steamapps` folder.
        assert!(scan_active_downloads(std::slice::from_ref(&root)).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
