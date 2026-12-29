//! Alternate storage for processes denied write access to AppData.
use crate::profile::Profile;
use std::io;
use std::path::{Path, PathBuf};

/// A QA binary must never read or write the installed client's profile or
/// WebView data. Do not override process-wide AppData inherited by children.
fn client_folder(variable: &str) -> Option<PathBuf> {
    if cfg!(feature = "qa-profile") {
        let exe = std::env::current_exe().ok()?;
        return Some(exe.parent()?.join("RustSteamData"));
    }
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(|base| PathBuf::from(base).join("RustSteam"))
}

pub fn profile_folder() -> Option<PathBuf> {
    client_folder("APPDATA")
}

pub fn chat_folder() -> Option<PathBuf> {
    Some(client_folder("LOCALAPPDATA")?.join("SteamChat"))
}

pub fn private_alternative() -> Option<PathBuf> {
    if cfg!(feature = "qa-profile") {
        return Some(profile_folder()?.join("Recovery"));
    }
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    if !home.is_absolute() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if dir.starts_with(&home) {
        return Some(dir.join("RustSteamData"));
    }
    Some(home.join(".ruststeam"))
}

// A shared directory keeps Debug, Release and an updated EXE on the same
// recovery profile. Respect custom APPDATA roots and older portable copies.
pub fn profile_alternative(primary: &Path) -> Option<PathBuf> {
    let roaming = primary.parent()?.parent()?;
    if cfg!(feature = "qa-profile") && primary.parent() == profile_folder().as_deref() {
        return private_alternative();
    }
    if roaming.ends_with("AppData/Roaming") {
        return Some(roaming.with_file_name("LocalLow").join("RustSteam"));
    }
    private_alternative()
}

pub fn open_profile(primary: &Path) -> io::Result<(Profile, PathBuf)> {
    if let Some(legacy) = private_alternative() {
        let file = legacy.join("profile.txt");
        if file.try_exists()? {
            return Profile::load(&file).map(|profile| (profile, file));
        }
    }
    load_profile(primary, profile_alternative(primary).as_deref())
}

// Select once on the loading thread. Never replace a damaged file with defaults.
pub fn load_profile(primary: &Path, alternative: Option<&Path>) -> io::Result<(Profile, PathBuf)> {
    if let Some(dir) = alternative {
        let other = dir.join("profile.txt");
        if other.try_exists()? {
            return Profile::load(&other).map(|p| (p, other));
        }
    }
    Profile::load(primary).map(|p| (p, primary.to_owned()))
}

pub fn save_profile(
    profile: &Profile,
    path: &mut PathBuf,
    alternative: Option<&Path>,
) -> io::Result<()> {
    match profile.save(path) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            let Some(dir) = alternative else {
                return Err(err);
            };
            let other = dir.join("profile.txt");
            if other == *path {
                return Err(err);
            }
            profile.save_new(&other)?;
            *path = other;
            Ok(())
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "qa-profile")]
    #[test]
    fn isolated_client_files_stay_beside_the_qa_executable() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("RustSteamData");
        assert_eq!(profile_folder().unwrap(), dir);
        assert_eq!(chat_folder().unwrap(), dir.join("SteamChat"));
        assert_eq!(
            crate::settings::Settings::default_path().unwrap(),
            dir.join("settings.ini")
        );
        assert_eq!(
            crate::log::default_log_path().unwrap(),
            dir.join("ruststeam.log")
        );
        assert_eq!(
            profile_alternative(&dir.join("profile.txt")).unwrap(),
            dir.join("Recovery")
        );
        assert_eq!(private_alternative().unwrap(), dir.join("Recovery"));
    }

    #[test]
    fn standard_roaming_profile_uses_shared_recovery_across_executables() {
        let file = Path::new("user/AppData/Roaming/RustSteam/profile.txt");
        assert_eq!(
            profile_alternative(file).as_deref(),
            Some(Path::new("user/AppData/LocalLow/RustSteam"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn sharing_violation_saves_all_changes_and_reopens_the_same_copy() {
        use std::fs::File;
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("rs-sharing-{}", std::process::id()));
        let primary = dir.join("original.txt");
        let mut current = primary.clone();
        let mut p = Profile::default();
        p.set_note(1, "original");
        p.save(&primary).unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(1)
            .open(&primary)
            .unwrap();
        p.brand = "Библиотека".into();
        let other = dir.join("profile.txt");
        std::fs::write(&other, "another instance").unwrap();
        assert!(save_profile(&p, &mut current, Some(&dir)).is_err());
        assert_eq!(current, primary);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "another instance");
        std::fs::remove_file(other).unwrap();
        save_profile(&p, &mut current, Some(&dir)).unwrap();
        drop(lock);
        assert_eq!(current, dir.join("profile.txt"));
        p.favorites.insert(2);
        p.collections.insert("Вечер".into(), [2].into());
        save_profile(&p, &mut current, Some(&dir)).unwrap();
        assert_eq!(
            load_profile(&primary, Some(&dir)).unwrap(),
            (p.clone(), current.clone())
        );
        p.favorites.clear();
        p.collections.get_mut("Вечер").unwrap().remove(&2);
        save_profile(&p, &mut current, Some(&dir)).unwrap();
        assert_eq!(load_profile(&primary, Some(&dir)).unwrap().0, p);
        assert!(Profile::load(&primary).unwrap().brand.is_empty());
        std::fs::remove_file(primary).unwrap();
        std::fs::remove_file(current).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn recovery_is_loaded_and_invalid_recovery_is_preserved() {
        let dir = std::env::temp_dir().join(format!("rs-recovery-{}", std::process::id()));
        let original = dir.join("original.txt");
        let recovery = dir.join("profile.txt");
        let mut p = Profile::default();
        p.set_note(1, "local");
        p.save(&recovery).unwrap();
        assert_eq!(
            load_profile(&original, Some(&dir)).unwrap(),
            (p, recovery.clone())
        );
        std::fs::write(&recovery, "invalid").unwrap();
        assert!(load_profile(&original, Some(&dir)).is_err());
        std::fs::remove_file(recovery).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
