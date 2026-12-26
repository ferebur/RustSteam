//! RustSteam core logic, kept separate from the UI so it can be tested
//! without opening a window. The binary in `src/main.rs` links this crate.

pub mod controller;
pub mod home;
pub mod log;
pub mod profile;
pub mod search;
pub mod settings;
pub mod steam;
pub mod streaks;
