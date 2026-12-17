//! Prints the Steam installation and its library folders found on this
//! machine. Diagnostic helper, not part of the shipped binary.
//!
//! Run with: `cargo run --example discover`.

use ruststeam::steam::discovery::{discover_library_folders, find_steam_root};

fn main() {
    match find_steam_root() {
        Ok(Some(root)) => println!("Steam root: {}", root.display()),
        Ok(None) => println!("Steam root: not found"),
        Err(err) => println!("Steam root error: {err}"),
    }

    println!("Libraries:");
    match discover_library_folders() {
        Ok(folders) => {
            for folder in folders {
                println!("{}", folder.display());
            }
        }
        Err(err) => println!("error: {err}"),
    }
}
