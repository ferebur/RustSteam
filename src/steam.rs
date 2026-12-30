//! Steam-specific logic: config file parsing, discovery of the installation
//! and library folders, launching installed games, and scanning of the
//! currently active downloads.

pub mod artwork;
pub mod discovery;
pub mod downloads;
pub mod exit;
pub mod launch;
pub mod library;
pub mod manifest;
pub mod news;
pub mod processes;
pub mod status;

/// Resolve built-in worker tools without searching PATH or a game directory.
#[cfg(windows)]
pub(crate) fn system32() -> std::io::Result<std::path::PathBuf> {
    let root: std::ffi::OsString = winreg::HKLM
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")?
        .get_value("SystemRoot")?;
    let root = std::path::PathBuf::from(root);
    if !root.is_absolute() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(root.join("System32"))
}
