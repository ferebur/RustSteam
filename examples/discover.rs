//! Prints the Steam installation and its library folders found on this
//! machine. Diagnostic helper, not part of the shipped binary.
//!
//! Run with: `cargo run --example discover`.

use ruststeam::steam::discovery::{discover_library_folders_with, find_steam_root};
use ruststeam::steam::manifest::scan_installed_games;

/// Bytes in one megabyte, for the `<size_on_disk in MB>` column.
const BYTES_PER_MB: u64 = 1_048_576;

fn main() {
    match find_steam_root() {
        Ok(Some(root)) => println!("Steam root: {}", root.display()),
        Ok(None) => println!("Steam root: not found"),
        Err(err) => println!("Steam root error: {err}"),
    }

    println!("Libraries:");
    // No override: detect the Steam root automatically.
    match discover_library_folders_with(None) {
        Ok(folders) => {
            for folder in &folders {
                println!("{}", folder.display());
            }

            let games = scan_installed_games(&folders);
            for game in &games {
                println!(
                    "{} | {} | {} MB | {}",
                    game.app_id,
                    game.name,
                    game.size_on_disk / BYTES_PER_MB,
                    game.library.display()
                );
            }
            println!("Total games: {}", games.len());
        }
        Err(err) => println!("error: {err}"),
    }
}
