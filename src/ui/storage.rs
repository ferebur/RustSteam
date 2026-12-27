//! Storage is a snapshot. No drive I/O is performed by a UI callback.
use super::{catalog::Catalog, format_size, initials, AppWindow, StorageGroup, StorageItem};
use ruststeam::scan::Drive;
use ruststeam::steam::manifest::InstalledGame;
use slint::{Model, ModelRc, SharedString, VecModel};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn selected(app: &AppWindow) -> Option<StorageGroup> {
    let index = usize::try_from(app.get_storage_index()).ok()?;
    app.get_storage_groups().row_data(index)
}

pub(super) fn populate(app: &AppWindow, catalog: &Catalog) {
    let (total, groups) = summarize(&catalog.games, &catalog.drives);
    let old = selected(app);
    let keep = old.as_ref().and_then(|prev| {
        groups
            .iter()
            .position(|g| g.path == prev.path && g.drive == prev.drive)
    });
    let already_had_drives = app
        .get_storage_groups()
        .row_data(0)
        .is_some_and(|g| g.drive);
    let index = if already_had_drives || catalog.drives.is_empty() {
        keep.unwrap_or(0)
    } else {
        0
    };
    let discarded = old.is_some_and(|selection| selection.drive) && keep.is_none();
    app.set_storage_total(total);
    app.set_storage_groups(ModelRc::new(VecModel::from(groups)));
    app.set_storage_index(index as i32);
    if discarded {
        app.invoke_dismiss_scan();
    }
}

fn size_text(bytes: u128) -> SharedString {
    match u64::try_from(bytes) {
        Ok(0) | Err(_) => "—".into(),
        Ok(size) => format_size(size).into(),
    }
}

fn used(games: &[&InstalledGame]) -> u128 {
    games.iter().map(|g| u128::from(g.size_on_disk)).sum()
}

fn group(path: &Path, drive: Option<bool>, mut games: Vec<&InstalledGame>) -> StorageGroup {
    let bytes = used(&games);
    games.sort_by_key(|game| Reverse(game.size_on_disk));
    let mut items = Vec::with_capacity(games.len());
    let mut offset = 0u128;
    let denominator = bytes.max(1) as f64;
    for game in games {
        let size = u128::from(game.size_on_disk);
        items.push(StorageItem {
            app_id: game.app_id as i32,
            name: game.name.as_str().into(),
            initials: initials(&game.name),
            size_text: size_text(size),
            offset: (offset as f64 / denominator) as f32,
            share: (size as f64 / denominator) as f32,
        });
        offset += size;
    }
    let mut alphabetical: Vec<i32> = (0..items.len() as i32).collect();
    alphabetical.sort_by_cached_key(|&index| items[index as usize].name.to_lowercase());
    StorageGroup {
        path: path.to_string_lossy().as_ref().into(),
        drive: drive.is_some(),
        scannable: drive == Some(true),
        size_text: size_text(bytes),
        items: ModelRc::new(VecModel::from(items)),
        alphabetical: ModelRc::new(VecModel::from(alphabetical)),
    }
}

fn summarize(games: &[InstalledGame], drives: &[Drive]) -> (SharedString, Vec<StorageGroup>) {
    let mut libraries = BTreeMap::<&Path, Vec<&InstalledGame>>::new();
    let mut volumes: Vec<_> = drives.iter().map(|d| (d, Vec::new())).collect();
    let mut total = 0u128;
    for game in games {
        let local = game.install_dir.is_empty() && game.state_flags == 0;
        if !local {
            libraries.entry(&game.library).or_default().push(game);
        }
        if let Some((_, entries)) = volumes
            .iter_mut()
            .find(|(d, _)| game.library.starts_with(&d.root))
        {
            entries.push(game);
        }
        // Count a title once, regardless of its presence in two views.
        total += u128::from(game.size_on_disk);
    }
    let mut libraries: Vec<_> = libraries.into_iter().collect();
    libraries.sort_by_key(|(_, games)| Reverse(used(games)));
    volumes.sort_by_key(|(d, games)| (Reverse(d.local), Reverse(used(games))));
    let groups = volumes
        .into_iter()
        .map(|(d, games)| group(&d.root, Some(d.local), games))
        .chain(
            libraries
                .into_iter()
                .map(|(path, games)| group(path, None, games)),
        )
        .collect();
    (size_text(total), groups)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (total, groups) = summarize(
            &[
                game("D", 10, "alpha", 1),
                game("C", 11, "other", 12),
                game("D", 12, "Bravo", 3),
            ],
            &[],
        );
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
        assert!(summarize(&[], &[]).1.is_empty());
        let (total, groups) = summarize(&[game("D", 1, "Unknown", 0)], &[]);
        assert_eq!(total, "—");
        let item = groups[0].items.row_data(0).unwrap();
        assert_eq!(item.size_text, "—");
        assert_eq!(item.share, 0.0);
    }

    #[cfg(windows)]
    #[test]
    fn all_drives_include_empty_targets_and_count_each_installation_once() {
        let drives = [
            Drive {
                root: r"C:\".into(),
                local: true,
            },
            Drive {
                root: r"D:\".into(),
                local: true,
            },
            Drive {
                root: r"Z:\".into(),
                local: false,
            },
        ];
        let mut local = game(r"d:\Игры\Test", 22, "Local", 3);
        local.state_flags = 0;
        let mut unmeasured = game(r"D:\Games", 23, "Manual", 0);
        unmeasured.state_flags = 0;
        let (total, groups) = summarize(
            &[
                game(r"D:\Steam", 11, "One", 1),
                game(r"D:\More", 12, "Two", 4),
                local,
                unmeasured,
            ],
            &drives,
        );
        assert_eq!(total, "8 MB");
        assert_eq!(groups.len(), 5);
        assert_eq!(groups[0].path, r"D:\");
        assert_eq!(groups[0].items.row_count(), 4);
        assert_eq!(groups[0].size_text, "8 MB");
        assert_eq!(groups[0].items.row_data(3).unwrap().share, 0.0);
        assert_eq!(groups[1].items.row_count(), 0);
        assert!(groups[1].scannable);
        assert!(groups[2].drive && !groups[2].scannable);
        assert!(!groups[3].drive && !groups[3].scannable);
    }
}
