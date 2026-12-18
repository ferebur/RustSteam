//! Steam-specific logic: config file parsing, discovery of the installation
//! and library folders, and launching installed games.

pub mod discovery;
pub mod launch;
pub mod library;
pub mod manifest;
