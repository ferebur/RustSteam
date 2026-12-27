//! Space used by installed titles, as reported by Steam's manifests.
//! Never walk installation directories or query a disk on the UI thread.

use super::{format_size, AppWindow, StorageGroup, StorageItem};
use ruststeam::steam::manifest::InstalledGame;
use slint::{ModelRc, SharedString, VecModel};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn populate(app: &AppWindow, games: &[InstalledGame]) {
    let (total, groups) = summarize(games);
    app.set_storage_total(total);
    app.set_storage_groups(ModelRc::new(VecModel::from(groups)));
}

fn size_text(bytes: u128) -> SharedString {
    // Missing or malformed SizeOnDisk fields are parsed as zero.
    match u64::try_from(bytes) {
        Ok(0) | Err(_) => "—".into(),
        Ok(size) => format_size(size).into(),
    }
}

fn summarize(games: &[InstalledGame]) -> (SharedString, Vec<StorageGroup>) {
    let mut libraries = BTreeMap::<&Path, Vec<&InstalledGame>>::new();
    let mut total = 0u128;
    for game in games {
        // Local shortcuts have no Steam manifest or measured installation size.
        if game.install_dir.is_empty() && game.state_flags == 0 {
            continue;
        }
        libraries.entry(&game.library).or_default().push(game);
        total += u128::from(game.size_on_disk);
    }

    let mut libraries = libraries.into_iter().collect::<Vec<_>>();
    // Most installations keep shared redistributables in the Steam root.
    // Open the library with the largest footprint first.
    libraries.sort_by_key(|(_, games)| {
        Reverse(
            games
                .iter()
                .map(|g| u128::from(g.size_on_disk))
                .sum::<u128>(),
        )
    });
    let mut groups = Vec::with_capacity(libraries.len());
    for (path, mut games) in libraries {
        let bytes: u128 = games.iter().map(|g| u128::from(g.size_on_disk)).sum();
        games.sort_by_key(|game| Reverse(game.size_on_disk));
        let mut items = Vec::with_capacity(games.len());
        let mut offset = 0u128;
        // A zero-size group uses the empty track, with no division by zero.
        let denominator = bytes.max(1) as f64;
        for game in games {
            let size = u128::from(game.size_on_disk);
            items.push(StorageItem {
                app_id: game.app_id as i32,
                name: game.name.as_str().into(),
                size_text: size_text(size),
                offset: (offset as f64 / denominator) as f32,
                share: (size as f64 / denominator) as f32,
            });
            offset += size;
        }
        // An index keeps the chart and its colors stable when sorting by name.
        let mut alphabetical: Vec<i32> = (0..items.len() as i32).collect();
        alphabetical.sort_by_cached_key(|&index| items[index as usize].name.to_lowercase());
        groups.push(StorageGroup {
            path: path.to_string_lossy().as_ref().into(),
            size_text: size_text(bytes),
            items: ModelRc::new(VecModel::from(items)),
            alphabetical: ModelRc::new(VecModel::from(alphabetical)),
        });
    }
    (size_text(total), groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn game(library: &str, app_id: u32, name: &str, megabytes: u64) -> InstalledGame {
        InstalledGame {
            app_id,
            name: name.into(),
            library: library.into(),
            size_on_disk: megabytes * 1_048_576,
            install_dir: String::new(),
            state_flags: 4,
            last_updated: 0,
            last_played: None,
            bytes_to_download: 0,
        }
    }

    #[test]
    fn groups_by_library_and_orders_each_by_size_and_title() {
        let (total, groups) = summarize(&[
            game("D", 10, "alpha", 1),
            game("C", 11, "other", 12),
            game("D", 12, "Bravo", 3),
        ]);
        assert_eq!(total, "16 MB");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].path, "C");
        let second = &groups[1];
        assert_eq!(second.path, "D");
        assert_eq!(second.size_text, "4 MB");
        let first = second.items.row_data(0).unwrap();
        assert_eq!(first.app_id, 12);
        assert_eq!(first.share, 0.75);
        assert_eq!(second.items.row_data(1).unwrap().offset, 0.75);
        assert_eq!(second.alphabetical.row_data(0), Some(1));
    }

    #[test]
    fn handles_empty_and_unknown_sizes_without_inventing_disk_usage() {
        assert!(summarize(&[]).1.is_empty());
        let (total, groups) = summarize(&[game("D", 1, "Unknown", 0)]);
        assert_eq!(total, "—");
        let item = groups[0].items.row_data(0).unwrap();
        assert_eq!(item.size_text, "—");
        assert_eq!(item.share, 0.0);
    }
}
