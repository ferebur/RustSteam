//! Steam-specific logic: config file parsing, discovery of the installation
//! and library folders, launching installed games, and scanning of the
//! currently active downloads.

pub mod artwork;
pub mod discovery;
pub mod downloads;
pub mod launch;
pub mod library;
pub mod manifest;
pub mod processes;
pub mod status;
